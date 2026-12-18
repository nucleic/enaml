use enaml_formatter::{FormatOptions, format_source};
use encoding_rs::Encoding;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "\
Usage: enaml-format [OPTIONS] [PATH ...]

Format Enaml and Python source with the Rowan parser.

Options:
  -w, --write             Write formatted source back to files
      --check             Check whether files are already formatted
      --diff              Print a unified-style full diff
      --line-width WIDTH  Set the output line width [default: 88]
      --stdin-filename    Name used for stdin diagnostics
  -h, --help              Print help
  -V, --version           Print version
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Stdout,
    Check,
    Diff,
    Write,
}

struct Arguments {
    mode: Mode,
    options: FormatOptions,
    stdin_filename: Option<String>,
    paths: Vec<PathBuf>,
}

struct Job {
    label: String,
    path: Option<PathBuf>,
    original: Vec<u8>,
    formatted: Vec<u8>,
}

fn main() -> ExitCode {
    match run() {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(1),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<usize, String> {
    let arguments = parse_arguments()?;
    if arguments.mode == Mode::Stdout && arguments.paths.len() > 1 {
        return Err("stdout mode accepts one file or stdin".to_string());
    }

    let paths = if arguments.paths.is_empty() {
        vec![PathBuf::from("-")]
    } else {
        expand_paths(&arguments.paths)?
    };
    if arguments.mode == Mode::Write && paths.iter().any(|path| path == Path::new("-")) {
        return Err("--write cannot be used with stdin".to_string());
    }
    let mut jobs = Vec::new();
    for path in paths {
        jobs.push(create_job(
            path,
            arguments.stdin_filename.as_deref(),
            &arguments.options,
        )?);
    }

    let changed = jobs
        .iter()
        .filter(|job| job.original != job.formatted)
        .count();
    match arguments.mode {
        Mode::Stdout => {
            io::stdout()
                .write_all(&jobs[0].formatted)
                .map_err(|error| format!("failed to write stdout: {error}"))?;
        }
        Mode::Check => {
            for job in jobs.iter().filter(|job| job.original != job.formatted) {
                eprintln!("would reformat {}", job.label);
            }
        }
        Mode::Diff => {
            for job in jobs.iter().filter(|job| job.original != job.formatted) {
                print_diff(job)?;
            }
        }
        Mode::Write => {
            for job in jobs.iter().filter(|job| job.original != job.formatted) {
                let path = job
                    .path
                    .as_ref()
                    .ok_or_else(|| "--write cannot be used with stdin".to_string())?;
                fs::write(path, &job.formatted)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                println!("reformatted {}", job.label);
            }
        }
    }
    Ok(if arguments.mode == Mode::Check {
        changed
    } else {
        0
    })
}

fn parse_arguments() -> Result<Arguments, String> {
    let mut mode = Mode::Stdout;
    let mut options = FormatOptions::default();
    let mut stdin_filename = None;
    let mut paths = Vec::new();
    let mut arguments = std::env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == "--help" || argument == "-h" {
            print!("{HELP}");
            std::process::exit(0);
        }
        if argument == "--version" || argument == "-V" {
            println!("enaml-format {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        if argument == "--write" || argument == "-w" {
            set_mode(&mut mode, Mode::Write)?;
        } else if argument == "--check" {
            set_mode(&mut mode, Mode::Check)?;
        } else if argument == "--diff" {
            set_mode(&mut mode, Mode::Diff)?;
        } else if argument == "--line-width" {
            let width = arguments
                .next()
                .ok_or_else(|| "--line-width requires a value".to_string())?;
            options.line_width = parse_line_width(width)?;
        } else if let Some(width) = argument
            .to_str()
            .and_then(|argument| argument.strip_prefix("--line-width="))
        {
            options.line_width = width
                .parse()
                .map_err(|_| format!("invalid line width: {width}"))?;
        } else if argument == "--stdin-filename" {
            stdin_filename = Some(
                arguments
                    .next()
                    .ok_or_else(|| "--stdin-filename requires a value".to_string())?
                    .to_string_lossy()
                    .into_owned(),
            );
        } else if let Some(filename) = argument
            .to_str()
            .and_then(|argument| argument.strip_prefix("--stdin-filename="))
        {
            stdin_filename = Some(filename.to_string());
        } else if argument.to_string_lossy().starts_with('-') && argument != "-" {
            return Err(format!("unknown option: {}", argument.to_string_lossy()));
        } else {
            paths.push(PathBuf::from(argument));
        }
    }

    Ok(Arguments {
        mode,
        options,
        stdin_filename,
        paths,
    })
}

fn set_mode(mode: &mut Mode, requested: Mode) -> Result<(), String> {
    if *mode != Mode::Stdout && *mode != requested {
        return Err("--write, --check, and --diff are mutually exclusive".to_string());
    }
    *mode = requested;
    Ok(())
}

fn parse_line_width(width: OsString) -> Result<u16, String> {
    let width = width.to_string_lossy();
    width
        .parse()
        .map_err(|_| format!("invalid line width: {width}"))
}

fn expand_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut expanded = Vec::new();
    for path in paths {
        if path == Path::new("-") {
            expanded.push(path.clone());
        } else if path.is_dir() {
            collect_directory(path, &mut expanded)?;
        } else if path.exists() {
            expanded.push(path.clone());
        } else {
            return Err(format!("{}: file not found", path.display()));
        }
    }
    expanded.sort();
    expanded.dedup();
    Ok(expanded)
}

fn collect_directory(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in
        fs::read_dir(directory).map_err(|error| format!("{}: {error}", directory.display()))?
    {
        let path = entry
            .map_err(|error| format!("{}: {error}", directory.display()))?
            .path();
        if path.is_dir() {
            collect_directory(&path, files)?;
        } else if matches!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("py" | "enaml")
        ) {
            files.push(path);
        }
    }
    Ok(())
}

fn create_job(
    path: PathBuf,
    stdin_filename: Option<&str>,
    options: &FormatOptions,
) -> Result<Job, String> {
    let (label, path, original) = if path == Path::new("-") {
        let mut bytes = Vec::new();
        io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|error| format!("failed to read stdin: {error}"))?;
        (stdin_filename.unwrap_or("<stdin>").to_string(), None, bytes)
    } else {
        let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        (path.display().to_string(), Some(path), bytes)
    };
    let formatted = format_bytes(&label, &original, options)?;
    Ok(Job {
        label,
        path,
        original,
        formatted,
    })
}

fn format_bytes(label: &str, bytes: &[u8], options: &FormatOptions) -> Result<Vec<u8>, String> {
    let newline = if bytes.windows(2).any(|window| window == b"\r\n") {
        "\r\n"
    } else if bytes.contains(&b'\r') && !bytes.contains(&b'\n') {
        "\r"
    } else {
        "\n"
    };
    let decoded =
        enaml_lexer::decode_source_bytes(bytes).map_err(|error| format!("{label}: {error}"))?;
    let normalized = decoded.text.replace("\r\n", "\n").replace('\r', "\n");
    let mut formatted = format_source(&normalized, options)
        .map_err(|error| format!("{label}: {error}"))?
        .into_string();
    if newline != "\n" {
        formatted = formatted.replace('\n', newline);
    }
    let encoding = Encoding::for_label(decoded.encoding.as_bytes())
        .ok_or_else(|| format!("{label}: unknown encoding {}", decoded.encoding))?;
    let (encoded, _, had_errors) = encoding.encode(&formatted);
    if had_errors {
        return Err(format!(
            "{label}: formatted output cannot be encoded as {}",
            decoded.encoding
        ));
    }
    let mut output = Vec::with_capacity(encoded.len() + 3);
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        output.extend_from_slice(&[0xef, 0xbb, 0xbf]);
    }
    output.extend_from_slice(&encoded);
    Ok(output)
}

fn print_diff(job: &Job) -> Result<(), String> {
    let old = String::from_utf8_lossy(&job.original);
    let new = String::from_utf8_lossy(&job.formatted);
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "--- {}", job.label).map_err(|error| error.to_string())?;
    writeln!(stdout, "+++ {}", job.label).map_err(|error| error.to_string())?;
    let old_lines = old.lines().count();
    let new_lines = new.lines().count();
    writeln!(stdout, "@@ -1,{old_lines} +1,{new_lines} @@").map_err(|error| error.to_string())?;
    for line in old.lines() {
        writeln!(stdout, "-{line}").map_err(|error| error.to_string())?;
    }
    for line in new.lines() {
        writeln!(stdout, "+{line}").map_err(|error| error.to_string())?;
    }
    Ok(())
}
