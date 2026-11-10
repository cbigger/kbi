//! `kbi`: KBI's command-line tool.

use std::process::ExitCode;

const USAGE: &str = "usage: kbi <command>

  connect                                    stdio bridge to the kernel, for MCP clients
  server reset <server> [--agent <user>]     clear a server's failed units (root)";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command] if command == "connect" => kbi_cli::connect::run().await,
        [command, rest @ ..] if command == "server" => kbi_cli::server::run(rest),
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
