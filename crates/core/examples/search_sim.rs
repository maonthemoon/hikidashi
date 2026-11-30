use hikidashi_core::sim;
use std::env;
use std::io;
use std::path::Path;
use std::process::ExitCode;

fn run() -> Result<sim::Report, String> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or("usage: search_sim <cases.toml> [--only <id>] [--show <id>]")?;
    let mut only = None;
    let mut show = None;
    while let Some(flag) = args.next() {
        let target = match flag.to_str() {
            Some("--only") if only.is_none() => &mut only,
            Some("--show") if show.is_none() => &mut show,
            _ => return Err(format!("unexpected argument: {flag:?}")),
        };
        let id = args.next().and_then(|value| value.into_string().ok()).filter(|id| !id.starts_with("--"))
            .ok_or_else(|| format!("missing case id after {flag:?}"))?;
        *target = Some(id);
    }
    sim::run(Path::new(&path), only.as_deref(), show.as_deref(), io::stdout().lock())
}

fn main() -> ExitCode {
    match run() {
        Ok(report) => ExitCode::from(u8::from(report.ng > 0)),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
