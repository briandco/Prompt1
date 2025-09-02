use std::path::PathBuf;
use structopt::StructOpt;

use crate::choice::Choice;
use crate::parse;

#[derive(Debug, StructOpt, Clone)]
#[structopt(name = "choose", about = "`choose` sections from each line of files")]
#[structopt(setting = structopt::clap::AppSettings::AllowLeadingHyphen)]
pub struct Opt {
    /// Choose fields by character number
    #[structopt(short, long)]
    pub character_wise: bool,

    /// Activate debug mode
    #[structopt(short, long)]
    #[allow(unused)]
    pub debug: bool,

    /// Use exclusive ranges, similar to array indexing in many programming languages
    #[structopt(short = "x", long)]
    pub exclusive: bool,

    /// Specify field separator other than whitespace, using Rust `regex` syntax
    #[structopt(short, long)]
    pub field_separator: Option<String>,

    /// Input file
    #[structopt(short, long, parse(from_os_str))]
    pub input: Option<PathBuf>,

    /// Use non-greedy field separators
    #[structopt(short, long)]
    pub non_greedy: bool,

    /// Index from 1 instead of 0
    #[structopt(long)]
    pub one_indexed: bool,

    /// Specify output field separator
    #[structopt(short, long, parse(from_str = parse::output_field_separator))]
    pub output_field_separator: Option<String>,

    /// Number of threads to use for parallel processing (0 = auto-detect, 1 = sequential)
    #[structopt(short, long, default_value = "0")]
    pub threads: usize,

    /// Chunk size for parallel processing (lines per batch)
    #[structopt(long, default_value = "1000")]
    pub chunk_size: usize,

    /// Buffer size for parallel processing pipeline
    #[structopt(long, default_value = "10000")]
    pub buffer_size: usize,

    /// Force sequential processing (disable parallelization)
    #[structopt(long)]
    pub sequential: bool,

    /// Enable streaming mode for very large files (uses less memory)
    #[structopt(long)]
    pub streaming: bool,

    /// Performance profiling mode (shows processing statistics)
    #[structopt(long)]
    pub profile: bool,

    /// Fields to print. Either a, a:b, a..b, or a..=b, where a and b are integers. The beginning
    /// or end of a range can be omitted, resulting in including the beginning or end of the line,
    /// respectively. a:b is inclusive of b (unless overridden by -x). a..b is
    /// exclusive of b and a..=b is inclusive of b.
    #[structopt(required = true, min_values = 1, parse(try_from_str = parse::choice))]
    pub choices: Vec<Choice>,
}

impl Opt {
    /// Get the effective number of threads to use
    pub fn effective_threads(&self) -> usize {
        if self.sequential {
            1
        } else if self.threads == 0 {
            rayon::current_num_threads()
        } else {
            self.threads
        }
    }

    /// Check if parallel processing should be enabled
    pub fn should_use_parallel(&self) -> bool {
        !self.sequential && self.effective_threads() > 1
    }

    /// Validate threading configuration
    pub fn validate_threading_config(&self) -> Result<(), String> {
        if self.threads > 0 && self.threads > rayon::max_num_threads() {
            return Err(format!(
                "Thread count {} exceeds maximum available threads ({})",
                self.threads,
                rayon::max_num_threads()
            ));
        }

        if self.chunk_size == 0 {
            return Err("Chunk size must be greater than 0".to_string());
        }

        if self.buffer_size == 0 {
            return Err("Buffer size must be greater than 0".to_string());
        }

        if self.chunk_size > self.buffer_size {
            return Err("Chunk size cannot be larger than buffer size".to_string());
        }

        Ok(())
    }
}