macro_rules! ensure {
    ($c:expr => $f:literal $($t:tt)*) => { if !$c { return Err(format!($f $($t)*)); } };
    ($c:expr => $m:expr) => { if !$c { return Err($m.into()); } };
}
macro_rules! ok {
    ($e:expr => $v:ident => $($t:tt)+) => { match $e { Ok(v) => v, Err($v) => return Err(format!($($t)+)) } };
    ($e:expr => $f:literal $($t:tt)*) => { match $e { Ok(v) => v, Err(_) => return Err(format!($f $($t)*)) } };
}
macro_rules! opt {
    ($e:expr => $f:literal $($t:tt)*) => { match $e { Some(v) => v, None => return Err(format!($f $($t)*)) } };
    ($e:expr => $m:expr) => { match $e { Some(v) => v, None => return Err($m.into()) } };
}
mod lint_repo;
mod package;
mod released_identity;
mod test_install;
mod test_package;
mod test_snippets;
mod test_wasi;
mod toml_min;
mod zip_store;
use std::process::ExitCode;
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("Usage: cargo xtask <version|package|lint-repo|test-package|test-snippets|test-wasi|test-install|verify-released-identity> [options]");
        return ExitCode::from(2);
    }
    let root = std::env::current_dir().expect("cannot determine current working directory");
    let (cmd, a) = (args[0].as_str(), &args[1..]);
    let res = match cmd {
        "version" => package::flag(a, "--tag")
            .and_then(|t| package::identity(&root, t.as_deref()))
            .map(|id| println!("version={}", id.2)),
        "package" => package::run_cli(&root, a).map(|s| println!("{s}")),
        "test-package" => test_package::run(&root, a),
        "test-snippets" => test_snippets::run(&root, a),
        "test-wasi" => test_wasi::run(&root, a),
        "test-install" => test_install::run(&root, a),
        "verify-released-identity" => released_identity::run(&root),
        "lint-repo" => lint_repo::run(&root),
        other => Err(format!("Unknown xtask subcommand: {other}")),
    };
    let is_test = cmd.starts_with("test-") || cmd == "verify-released-identity";
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::from(if is_test { 1 } else { 2 })
        }
    }
}
