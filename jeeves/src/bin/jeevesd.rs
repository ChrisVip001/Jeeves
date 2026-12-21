//! Local Jeeves service process. Clients (CLI, web, desktop, phone) connect to it.
use jeeves::{GeneralHost, home, service};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = async {
        if args.first().is_some_and(|arg| arg == "replace") {
            return jeeves::workbench::replace_text(&args[1..]);
        }
        if args.first().is_some_and(|arg| arg == "read-public") {
            return jeeves::workbench::read_public(&args[1..]).await;
        }
        if args.iter().any(|arg| arg == "-V" || arg == "--version") {
            println!("jeevesd {}", env!("CARGO_PKG_VERSION"));
            return Ok(0);
        }
        if args.iter().any(|arg| arg == "-h" || arg == "--help") {
            println!(
                "Usage: jeevesd [--port N] [--no-open] [--json] [--background] [--daemon]\nLocal Jeeves service on loopback."
            );
            return Ok(0);
        }
        let home = home().map_err(|error| error.to_string())?;
        let host = GeneralHost::open(&home).map_err(|error| error.to_string())?;
        service::serve(&host, &args, None).await
    }
    .await;
    match result {
        Ok(code) => std::process::exit(code),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    }
}
