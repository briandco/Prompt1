use std::fs::File;
use std::io::{self, Read, Write};
use std::process;
use std::time::Instant;
use structopt::StructOpt;

#[macro_use]
extern crate lazy_static;

mod choice;
mod config;
mod error;
mod escape;
mod opt;
mod parallel;
mod parse;
mod parse_error;
mod reader;
mod result;
mod writeable;
mod writer;

use config::Config;
use error::Error;
use opt::Opt;
use parallel::{AdaptiveProcessor, ParallelConfig, ParallelProcessor};
use result::Result;
use writer::WriteReceiver;

fn main() {
    let opt = Opt::from_args();

    if let Err(e) = opt.validate_threading_config() {
        eprintln!("Configuration error: {}", e);
        process::exit(1);
    }

    let exit_result = if opt.should_use_parallel() {
        if opt.streaming {
            main_parallel_streaming_stdout(opt)
        } else {
            main_parallel_batch_stdout(opt)
        }
    } else {
        let stdout = io::stdout();
        let lock = stdout.lock();
        match opt.input {
            Some(_) => main_sequential(opt, &mut io::BufWriter::new(lock)),
            None => main_sequential(opt, &mut io::LineWriter::new(lock)),
        }
    };

    match exit_result {
        Ok(stats) => {
            if let Some(stats) = stats {
                eprintln!("Processing completed: {}", stats);
            }
        }
        Err(err) => {
            match err {
                Error::Io(e) => {
                    if e.kind() == io::ErrorKind::BrokenPipe {
                        // BrokenPipe means whoever is reading the output hung up
                    } else {
                        eprintln!("Failed to write to output: {}", e)
                    }
                }
                e => eprintln!("Error: {}", e),
            }
        }
    }
}

#[derive(Debug)]
pub struct ProcessingStats {
    lines_processed: usize,
    duration: std::time::Duration,
    threads_used: usize,
    mode: String,
}

impl std::fmt::Display for ProcessingStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} lines in {:.2}ms using {} threads ({})",
            self.lines_processed,
            self.duration.as_millis(),
            self.threads_used,
            self.mode
        )
    }
}

fn main_parallel_streaming_stdout(opt: Opt) -> Result<Option<ProcessingStats>> {
    let start_time = if opt.profile { Some(Instant::now()) } else { None };
    
    let config = Config::new(opt.clone());
    let parallel_config = ParallelConfig {
        threads: opt.effective_threads(),
        chunk_size: opt.chunk_size,
        buffer_size: opt.buffer_size,
    };

    let processor = ParallelProcessor::new(config, parallel_config);
    
    let lines = create_line_iterator(&opt)?;
    let lines_vec: Vec<String> = lines.collect();
    let line_count = lines_vec.len();

    let output_buffer = processor.process_lines_streaming_to_buffer(lines_vec.into_iter())?;
    io::stdout().write_all(&output_buffer)?;

    Ok(start_time.map(|start| ProcessingStats {
        lines_processed: line_count,
        duration: start.elapsed(),
        threads_used: opt.effective_threads(),
        mode: "parallel-streaming".to_string(),
    }))
}

fn main_parallel_batch_stdout(opt: Opt) -> Result<Option<ProcessingStats>> {
    let start_time = if opt.profile { Some(Instant::now()) } else { None };
    
    let config = Config::new(opt.clone());
    let parallel_config = ParallelConfig {
        threads: opt.effective_threads(),
        chunk_size: opt.chunk_size,
        buffer_size: opt.buffer_size,
    };

    let lines = read_all_lines(&opt)?;
    let line_count = lines.len();

    let processor = AdaptiveProcessor::new(config, parallel_config);
    let output_buffer = processor.process_adaptive_to_buffer(lines)?;
    io::stdout().write_all(&output_buffer)?;

    Ok(start_time.map(|start| ProcessingStats {
        lines_processed: line_count,
        duration: start.elapsed(),
        threads_used: opt.effective_threads(),
        mode: "parallel-batch".to_string(),
    }))
}

fn main_sequential<W: WriteReceiver>(
    opt: Opt,
    handle: &mut W,
) -> Result<Option<ProcessingStats>> {
    let start_time = if opt.profile { Some(Instant::now()) } else { None };
    
    let config = Config::new(opt.clone());
    let mut line_count = 0;

    let read = match &config.opt.input {
        Some(f) => match File::open(f) {
            Ok(fh) => Box::new(fh) as Box<dyn Read>,
            Err(e) => {
                eprintln!("Failed to open file: {}", e);
                process::exit(3);
            }
        },
        None => Box::new(io::stdin()) as Box<dyn Read>,
    };

    let mut reader = reader::BufReader::new(read);
    let mut buffer = String::new();

    while let Some(line) = reader.read_line(&mut buffer) {
        match line {
            Ok(l) => {
                line_count += 1;
                let l = if (config.opt.character_wise || config.opt.field_separator.is_some())
                    && l.ends_with('\n')
                {
                    &l[0..l.len().saturating_sub(1)]
                } else {
                    l
                };

                let l = l.trim_end();
                let choice_iter = &mut config.opt.choices.iter().peekable();

                while let Some(choice) = choice_iter.next() {
                    choice.print_choice(l, &config, handle)?;
                    if choice_iter.peek().is_some() {
                        handle.write_separator(&config)?;
                    }
                }

                handle.write(b"\n").map(|_| ())?
            }
            Err(e) => println!("Failed to read line: {}", e),
        }
    }

    Ok(start_time.map(|start| ProcessingStats {
        lines_processed: line_count,
        duration: start.elapsed(),
        threads_used: 1,
        mode: "sequential".to_string(),
    }))
}

fn read_all_lines(opt: &Opt) -> Result<Vec<String>> {
    let read: Box<dyn Read> = match &opt.input {
        Some(f) => match File::open(f) {
            Ok(fh) => Box::new(fh),
            Err(e) => {
                eprintln!("Failed to open file: {}", e);
                process::exit(3);
            }
        },
        None => Box::new(io::stdin()),
    };

    let mut reader = reader::BufReader::new(read);
    let mut buffer = String::new();
    let mut lines = Vec::new();

    while let Some(line) = reader.read_line(&mut buffer) {
        match line {
            Ok(l) => {
                lines.push(l.to_string());
            }
            Err(e) => {
                eprintln!("Failed to read line: {}", e);
                return Err(Error::Io(e));
            }
        }
    }

    Ok(lines)
}

fn create_line_iterator(opt: &Opt) -> Result<Box<dyn Iterator<Item = String> + Send>> {
    let read: Box<dyn Read + Send> = match &opt.input {
        Some(f) => match File::open(f) {
            Ok(fh) => Box::new(fh),
            Err(e) => {
                eprintln!("Failed to open file: {}", e);
                process::exit(3);
            }
        },
        None => {
            let mut stdin = io::stdin();
            let mut contents = String::new();
            stdin.read_to_string(&mut contents)?;
            return Ok(Box::new(contents.lines().map(|s| s.to_string()).collect::<Vec<_>>().into_iter()));
        }
    };

    Ok(Box::new(StreamingLineIterator::new(read)))
}

struct StreamingLineIterator {
    reader: reader::BufReader<Box<dyn Read + Send>>,
    buffer: String,
}

impl StreamingLineIterator {
    fn new(read: Box<dyn Read + Send>) -> Self {
        Self {
            reader: reader::BufReader::new(read),
            buffer: String::new(),
        }
    }
}

impl Iterator for StreamingLineIterator {
    type Item = String;

    fn next(&mut self) -> Option<Self::Item> {
        match self.reader.read_line(&mut self.buffer) {
            Some(Ok(line)) => Some(line.to_string()),
            _ => None,
        }
    }
}

unsafe impl Send for StreamingLineIterator {}