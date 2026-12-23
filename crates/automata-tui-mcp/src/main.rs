use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "usage: automata-tui-mcp [mcp]\n\n  mcp   serve the headless TUI MCP server on stdio (default)"
        );
        return ExitCode::SUCCESS;
    }
    match automata_tui_mcp::mcp::serve_stdio() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("automata-tui-mcp: {error}");
            ExitCode::FAILURE
        }
    }
}
