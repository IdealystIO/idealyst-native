//! `cargo run -p docs-build -- export` writes the MCP guides that docs pages
//! are the source of. With `--check` it writes nothing, and fails when a guide
//! no longer matches its pages.

use std::path::Path;
use std::process::ExitCode;

use docs_build::export;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let check = match args[..] {
        ["export"] => false,
        ["export", "--check"] => true,
        _ => {
            eprintln!("usage: cargo run -p docs-build -- export [--check]");
            return ExitCode::FAILURE;
        }
    };
    // This crate is `crates/docs/build` in the repository.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).expect("the crate is three folders deep");
    let guides = match export::guides(root) {
        Ok(guides) => guides,
        Err(problems) => {
            for problem in problems {
                eprintln!("{problem}");
            }
            return ExitCode::FAILURE;
        }
    };
    let stale = export::stale(root, &guides);
    for guide in &stale {
        let file = guide.file(root);
        if check {
            eprintln!("{} doesn't match its pages: run cargo run -p docs-build -- export", file.display());
        } else if let Err(e) = std::fs::write(&file, &guide.text) {
            eprintln!("{}: {e}", file.display());
            return ExitCode::FAILURE;
        } else {
            println!("wrote {}", file.display());
        }
    }
    if check && !stale.is_empty() {
        return ExitCode::FAILURE;
    }
    println!("{} guide(s) match their pages", guides.len());
    ExitCode::SUCCESS
}
