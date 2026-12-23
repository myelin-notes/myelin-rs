use migrate::output::{self, Options, RunError, Tools};
use std::{path::PathBuf, process::ExitCode};

const USAGE: &str = "usage: migrate check <repository> [--json] [--document <id>]
       migrate convert <repository> --out <new directory> [--json] [--document <id>]";

struct Arguments {
    source: PathBuf,
    out: Option<PathBuf>,
    document: Option<String>,
    json: bool,
}

fn parse(mut args: impl Iterator<Item = std::ffi::OsString>) -> Option<Arguments> {
    let convert = match args.next()?.to_str()? {
        "check" => false,
        "convert" => true,
        _ => return None,
    };
    let (mut source, mut out, mut document) = (None, None, None);
    let mut json = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => json = true,
            Some("--out") if convert && out.is_none() => out = Some(args.next()?.into()),
            Some("--document") if document.is_none() => {
                document = Some(args.next()?.into_string().ok()?);
            }
            Some(flag) if flag.starts_with('-') => return None,
            _ if source.is_none() => source = Some(arg.into()),
            _ => return None,
        }
    }
    (convert == out.is_some()).then_some(Arguments {
        source: source?,
        out,
        document,
        json,
    })
}

fn main() -> ExitCode {
    let Some(args) = parse(std::env::args_os().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    // A panic message could quote the document.
    std::panic::set_hook(Box::new(|info| {
        if let Some(at) = info.location() {
            eprintln!("internal error at {}:{}", at.file(), at.line());
        }
    }));
    let options = Options {
        source: &args.source,
        out: args.out.as_deref(),
        document: args.document.as_deref(),
    };
    let tools = Tools {
        convert: &migrate::convert,
        validate: &output::validate,
    };
    let summary = match output::run(&options, &tools) {
        Ok(summary) => summary,
        Err(error) => {
            match error {
                RunError::Source(refused) => eprintln!("repository refused: {refused:?}"),
                RunError::OutputOverlapsSource => {
                    eprintln!("the output must be separate from the repository");
                }
                RunError::OutputNotOurs => {
                    eprintln!("the output is not empty and was not made by this tool");
                }
                RunError::UnknownDocument => eprintln!("no such document"),
                RunError::Io(error) => eprintln!("I/O failure: {}", error.kind()),
            }
            return ExitCode::from(2);
        }
    };
    if args.json {
        println!("{}", serde_json::json!(summary));
    } else {
        print!("{}", output::render(&summary));
    }
    if summary.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
