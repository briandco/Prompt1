use std::sync::Arc;
use std::io::Write;
use rayon::prelude::*;
use crossbeam_channel::bounded;
use std::thread;

use crate::config::Config;
use crate::result::Result;
use crate::writer::WriteReceiver;
use crate::error::Error;

#[derive(Debug, Clone)]
pub struct ParallelConfig {
    pub threads: usize,
    pub chunk_size: usize,
    pub buffer_size: usize,
}

impl Default for ParallelConfig {
    fn default() -> Self {
        Self {
            threads: rayon::current_num_threads(),
            chunk_size: 1000,
            buffer_size: 10000,
        }
    }
}

#[derive(Debug)]
pub struct LineBatch {
    pub lines: Vec<String>,
    pub start_index: usize,
}

#[derive(Debug)]
pub struct ProcessedBatch {
    pub output: Vec<u8>,
    pub index: usize,
}

pub struct ParallelProcessor {
    config: Arc<Config>,
    parallel_config: ParallelConfig,
}

impl ParallelProcessor {
    pub fn new(config: Config, parallel_config: ParallelConfig) -> Self {
        rayon::ThreadPoolBuilder::new()
            .num_threads(parallel_config.threads)
            .build_global()
            .unwrap_or_else(|e| {
                eprintln!("Warning: Failed to configure thread pool: {}", e);
            });

        Self {
            config: Arc::new(config),
            parallel_config,
        }
    }
    #[allow(dead_code)]
    pub fn process_lines_parallel<W: WriteReceiver + Send>(
        &self,
        lines: Vec<String>,
        handle: &mut W,
    ) -> Result<()> {
        if lines.is_empty() {
            return Ok(());
        }

        if lines.len() < self.parallel_config.chunk_size {
            return self.process_lines_sequential(lines, handle);
        }

        let processed_batches: std::result::Result<Vec<_>, _> = lines
            .par_chunks(self.parallel_config.chunk_size)
            .enumerate()
            .map(|(batch_index, chunk)| {
                self.process_batch(chunk, batch_index)
                    .map_err(|e| Error::Config(format!("Batch processing error: {}", e)))
            })
            .collect();

        let mut batches = processed_batches?;
        batches.sort_by_key(|batch| batch.index);

        for batch in batches {
            handle.write_all(&batch.output)?;
        }

        Ok(())
    }

    // Fixed: return Vec<u8> instead of taking ownership of handle
    pub fn process_lines_streaming_to_buffer<I>(
        &self,
        lines: I,
    ) -> Result<Vec<u8>>
    where
        I: Iterator<Item = String> + Send + 'static,
    {
        let (batch_sender, batch_receiver) = bounded::<LineBatch>(self.parallel_config.buffer_size);
        let (result_sender, result_receiver) = bounded::<ProcessedBatch>(self.parallel_config.buffer_size);

        let config = Arc::clone(&self.config);
        let chunk_size = self.parallel_config.chunk_size;

        // Producer thread
        let producer_handle = thread::spawn(move || {
            let mut current_batch = Vec::with_capacity(chunk_size);
            let mut batch_index = 0;

            for line in lines {
                current_batch.push(line);
                
                if current_batch.len() >= chunk_size {
                    let batch = LineBatch {
                        lines: std::mem::replace(&mut current_batch, Vec::with_capacity(chunk_size)),
                        start_index: batch_index,
                    };
                    
                    if batch_sender.send(batch).is_err() {
                        break;
                    }
                    batch_index += 1;
                }
            }

            if !current_batch.is_empty() {
                let batch = LineBatch {
                    lines: current_batch,
                    start_index: batch_index,
                };
                let _ = batch_sender.send(batch);
            }
        });

        // Processing thread pool
        let processing_config = Arc::clone(&config);
        let processing_sender = result_sender.clone();
        let processing_receiver = batch_receiver.clone();
        
        thread::spawn(move || {
            processing_receiver
                .into_iter()
                .par_bridge()
                .for_each_with(processing_sender, |sender, batch| {
                    match process_batch_internal(&batch.lines, &processing_config) {
                        Ok(output) => {
                            let processed = ProcessedBatch {
                                output,
                                index: batch.start_index,
                            };
                            let _ = sender.send(processed);
                        }
                        Err(e) => {
                            eprintln!("Error processing batch {}: {}", batch.start_index, e);
                        }
                    }
                });
        });

        // Consumer: collect results in order
        let mut expected_index = 0;
        let mut pending_batches = std::collections::BTreeMap::<usize, Vec<u8>>::new();
        let mut final_output = Vec::new();

        for processed_batch in result_receiver {
            if processed_batch.index == expected_index {
                final_output.extend_from_slice(&processed_batch.output);
                expected_index += 1;

                while let Some(batch) = pending_batches.remove(&expected_index) {
                    final_output.extend_from_slice(&batch);
                    expected_index += 1;
                }
            } else {
                pending_batches.insert(processed_batch.index, processed_batch.output);
            }
        }

        producer_handle.join().map_err(|_| {
            Error::Config("Producer thread panicked".to_string())
        })?;

        Ok(final_output)
    }

    pub fn process_batch(&self, lines: &[String], batch_index: usize) -> Result<ProcessedBatch> {
        let output = process_batch_internal(lines, &self.config)?;
        Ok(ProcessedBatch {
            output,
            index: batch_index,
        })
    }

    pub fn process_lines_sequential<W: WriteReceiver>(
        &self,
        lines: Vec<String>,
        handle: &mut W,
    ) -> Result<()> {
        for line in lines {
            self.process_single_line(&line, handle)?;
        }
        Ok(())
    }

    pub fn process_single_line<W: WriteReceiver>(&self, line: &str, handle: &mut W) -> Result<()> {
        let trimmed_line = if (self.config.opt.character_wise || self.config.opt.field_separator.is_some())
            && line.ends_with('\n')
        {
            &line[0..line.len().saturating_sub(1)]
        } else {
            line
        };

        let trimmed_line = trimmed_line.trim_end();
        let mut choice_iter = self.config.opt.choices.iter().peekable();

        while let Some(choice) = choice_iter.next() {
            choice.print_choice(trimmed_line, &self.config, handle)?;
            if choice_iter.peek().is_some() {
                handle.write_separator(&self.config)?;
            }
        }

        handle.write(b"\n").map(|_| ())?;
        Ok(())
    }
}

pub fn process_batch_internal(lines: &[String], config: &Config) -> Result<Vec<u8>> {
    let mut output = Vec::with_capacity(lines.len() * 64);
    
    for line in lines {
        let trimmed_line = if (config.opt.character_wise || config.opt.field_separator.is_some())
            && line.ends_with('\n')
        {
            &line[0..line.len().saturating_sub(1)]
        } else {
            line
        };

        let trimmed_line = trimmed_line.trim_end();
        let mut choice_iter = config.opt.choices.iter().peekable();

        while let Some(choice) = choice_iter.next() {
            let mut line_output = Vec::new();
            {
                let mut temp_writer = TempWriter::new(&mut line_output);
                choice.print_choice(trimmed_line, config, &mut temp_writer)?;
                
                if choice_iter.peek().is_some() {
                    temp_writer.write_separator(config)?;
                }
            }
            output.extend_from_slice(&line_output);
        }
        
        output.push(b'\n');
    }

    Ok(output)
}

pub struct TempWriter<'a> {
    buffer: &'a mut Vec<u8>,
}

impl<'a> TempWriter<'a> {
    fn new(buffer: &'a mut Vec<u8>) -> Self {
        Self { buffer }
    }
}

impl<'a> Write for TempWriter<'a> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> WriteReceiver for TempWriter<'a> {}

pub struct AdaptiveProcessor {
    parallel_processor: ParallelProcessor,
    threshold: usize,
}

impl AdaptiveProcessor {
    pub fn new(config: Config, parallel_config: ParallelConfig) -> Self {
        let threshold = parallel_config.chunk_size;
        let parallel_processor = ParallelProcessor::new(config, parallel_config);
        
        Self {
            parallel_processor,
            threshold,
        }
    }

    // Fixed: return Vec<u8> instead of taking ownership
    pub fn process_adaptive_to_buffer(
        &self,
        lines: Vec<String>,
    ) -> Result<Vec<u8>> {
        if lines.len() >= self.threshold && rayon::current_num_threads() > 1 {
            self.parallel_processor.process_lines_streaming_to_buffer(lines.into_iter())
        } else {
            // Sequential processing to buffer
            let mut output = Vec::new();
            for line in lines {
                self.parallel_processor.process_single_line(&line, &mut output)?;
            }
            Ok(output)
        }
    }
}