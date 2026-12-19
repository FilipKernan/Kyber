use std::process::ExitCode;

use clap::Parser;

/// Build step 1 preflight: is this local endpoint good enough for Hermes?
///
/// Checks, in order:
///   1. /v1/models answers           -> prints the model id to pass to setup-profile.sh
///   2. context window >= 64,000     -> Hermes refuses smaller windows (llama.cpp /props only)
///   3. a forced tool call comes back as `tool_calls`, not as JSON text in `content`
///
/// Exit code 0 only if every check that could run passed.
#[derive(Parser)]
#[command(name = "kyber-check-endpoint", verbatim_doc_comment)]
struct Args {
    #[arg(long, default_value = "http://127.0.0.1:8080/v1")]
    base_url: String,
    /// model id (default: first from /v1/models)
    #[arg(long)]
    model: Option<String>,
    /// tool-call attempts; reliability matters more than one pass
    #[arg(long, default_value_t = 5)]
    tries: i64,
}

fn main() -> ExitCode {
    let a = Args::parse();
    let opts = kyber_check_endpoint::Options {
        base_url: a.base_url,
        model: a.model,
        tries: a.tries,
    };
    match kyber_check_endpoint::run(&opts, &mut std::io::stdout()) {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}
