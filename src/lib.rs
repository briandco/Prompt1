// src/lib.rs

// External crate imports
#[macro_use]
extern crate lazy_static;

// Module declarations
pub mod choice;
pub mod config;
pub mod error;
pub mod escape;
pub mod opt;
pub mod parallel;
pub mod parse;
pub mod parse_error;
pub mod reader;
pub mod result;
pub mod writeable;
pub mod writer;

// Re-export commonly used types for easier access
pub use config::Config;
pub use error::Error;
pub use opt::Opt;
pub use result::Result;

// Re-export main processing functions for library usage
pub use parallel::{AdaptiveProcessor, ParallelProcessor, ParallelConfig};
pub use writer::WriteReceiver;
pub use writeable::Writeable;

// Public API for library users
pub mod prelude {
    //! Common imports for library users
    pub use crate::choice::{Choice, ChoiceKind};
    pub use crate::config::Config;
    pub use crate::error::Error;
    pub use crate::opt::Opt;
    pub use crate::parallel::{AdaptiveProcessor, ParallelConfig, ParallelProcessor};
    pub use crate::result::Result;
    pub use crate::writer::WriteReceiver;
    pub use crate::writeable::Writeable;
}

// Library-level functions that can be used by external crates
use std::io::Read;

/// Process lines from any readable source
pub fn process_lines<R: Read, W: WriteReceiver>(
    reader: R,
    writer: &mut W,
    opt: Opt,
) -> Result<usize> {
    let config = Config::new(opt.clone());
    let mut line_count = 0;
    
    if opt.should_use_parallel() && !opt.streaming {
        // Use parallel processing for large datasets
        let parallel_config = ParallelConfig {
            threads: opt.effective_threads(),
            chunk_size: opt.chunk_size,
            buffer_size: opt.buffer_size,
        };
        
        let processor = AdaptiveProcessor::new(config, parallel_config);
        let lines = read_all_lines_from_reader(reader)?;
        line_count = lines.len();
        
        let output = processor.process_adaptive_to_buffer(lines)?;
        writer.write_all(&output)?;
    } else {
        // Use sequential processing
        let mut buf_reader = reader::BufReader::new(reader);
        let mut buffer = String::new();

        while let Some(line_result) = buf_reader.read_line(&mut buffer) {
            match line_result {
                Ok(line) => {
                    line_count += 1;
                    process_single_line(line, &config, writer)?;
                }
                Err(e) => return Err(Error::Io(e)),
            }
        }
    }
    
    Ok(line_count)
}

/// Process a single line with the given configuration
pub fn process_single_line<W: WriteReceiver>(
    line: &str,
    config: &Config,
    handle: &mut W,
) -> Result<()> {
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
        choice.print_choice(trimmed_line, config, handle)?;
        if choice_iter.peek().is_some() {
            handle.write_separator(config)?;
        }
    }

    handle.write(b"\n").map(|_| ())?;
    Ok(())
}

/// Read all lines from a reader into memory
pub fn read_all_lines_from_reader<R: Read>( reader: R) -> Result<Vec<String>> {
    let mut buf_reader = reader::BufReader::new(reader);
    let mut buffer = String::new();
    let mut lines = Vec::new();

    while let Some(line_result) = buf_reader.read_line(&mut buffer) {
        match line_result {
            Ok(line) => {
                lines.push(line.to_string());
            }
            Err(e) => return Err(Error::Io(e)),
        }
    }

    Ok(lines)
}

#[allow(clippy::redundant_closure)]
/// Create a configuration from command line options
pub fn create_config(opt: Opt) -> Result<Config> {
    // Validate the options first
    opt.validate_threading_config()
        .map_err(|e| Error::Config(e))?;
    
    Ok(Config::new(opt))
}

/// Utility function to parse choices from strings
pub fn parse_choices(choice_strs: &[String]) -> Result<Vec<choice::Choice>> {
    choice_strs
        .iter()
        .map(|s| parse::choice(s).map_err(|e| Error::Config(e.to_string())))
        .collect()
}

/// Get version information
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Get package name
pub fn name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

// #[cfg(test)]
// mod lib_tests {
//     use super::*;
//     use std::io::Cursor;

//     #[test]
//     fn test_process_lines_basic() {
//         let input = Cursor::new(b"hello\nworld\n");
//         let mut output = Vec::new();
//         let opt = create_test_opt();
        
//         let line_count = process_lines(input, &mut output, opt).unwrap();
//         assert_eq!(line_count, 2);
//         assert!(!output.is_empty());
//     }

//     #[test]
//     fn test_read_all_lines_from_reader() {
//         let input = Cursor::new(b"line1\nline2\nline3\n");
//         let lines = read_all_lines_from_reader(input).unwrap();
        
//         assert_eq!(lines.len(), 3);
//         assert!(lines[0].contains("line1"));
//         assert!(lines[1].contains("line2"));
//         assert!(lines[2].contains("line3"));
//     }

//     #[test]
//     fn test_create_config_valid() {
//         let opt = create_test_opt();
//         let config = create_config(opt);
//         assert!(config.is_ok());
//     }

//     #[test]
//     fn test_create_config_invalid() {
//         let opt = Opt {
//             chunk_size: 0, // Invalid
//             ..create_test_opt()
//         };
//         let config = create_config(opt);
//         assert!(config.is_err());
//     }

//     #[test]
//     fn test_parse_choices_valid() {
//         let choice_strs = vec!["1".to_string(), "2:5".to_string(), "3..=7".to_string()];
//         let choices = parse_choices(&choice_strs);
//         assert!(choices.is_ok());
//         assert_eq!(choices.unwrap().len(), 3);
//     }

//     #[test]
//     fn test_parse_choices_invalid() {
//         let choice_strs = vec!["invalid".to_string()];
//         let choices = parse_choices(&choice_strs);
//         assert!(choices.is_err());
//     }

//     #[test]
//     fn test_version_and_name() {
//         assert!(!version().is_empty());
//         assert!(!name().is_empty());
//     }

//     #[test]
//     fn test_process_single_line() {
//         let config = create_test_config();
//         let mut output = Vec::new();
        
//         process_single_line("test line", &config, &mut output).unwrap();
//         assert!(!output.is_empty());
//         assert!(output.ends_with(b"\n"));
//     }

//     #[test]
//     fn test_process_single_line_with_newline() {
//         let config = Config::new(Opt {
//             character_wise: true,
//             ..create_test_opt()
//         });
//         let mut output = Vec::new();
        
//         process_single_line("test\n", &config, &mut output).unwrap();
//         assert!(!output.is_empty());
//     }

//     #[test]
//     fn test_process_lines_parallel_path() {
//         let input = Cursor::new(b"line1\nline2\nline3\nline4\nline5\n");
//         let mut output = Vec::new();
//         let opt = Opt {
//             threads: 2,
//             sequential: false,
//             streaming: false,
//             chunk_size: 2,
//             ..create_test_opt()
//         };
        
//         let line_count = process_lines(input, &mut output, opt).unwrap();
//         assert_eq!(line_count, 5);
//         assert!(!output.is_empty());
//     }

//     // Helper functions for tests
//     fn create_test_opt() -> Opt {
//         use crate::choice::{Choice, ChoiceKind};
        
//         Opt {
//             character_wise: false,
//             debug: false,
//             exclusive: false,
//             field_separator: None,
//             input: None,
//             non_greedy: false,
//             one_indexed: false,
//             output_field_separator: None,
//             threads: 0,
//             chunk_size: 1000,
//             buffer_size: 10000,
//             sequential: false,
//             streaming: false,
//             profile: false,
//             choices: vec![Choice::new(0, 0, ChoiceKind::Single)],
//         }
//     }

//     fn create_test_config() -> Config {
//         Config::new(create_test_opt())
//     }
// }