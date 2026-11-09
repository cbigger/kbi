//! `kbi`: KBI's command-line tool.

use std::process::ExitCode;

const USAGE: &str = "usage: kbi connect

  connect    stdio bridge to the kernel, for MCP clients";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command] if command == "connect" => kbi_cli::connect::run().await,
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
