//! The meeting server alone, for machines without a screen or sound card.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(feature = "sound")]
    if args.first().is_some_and(|a| a == "partner") {
        if let Err(e) = rustysonus::partner::run(&args[1..]) {
            eprintln!("{}", e.unwrap_or_else(|| "partner INVITE [--bad-wifi] [--for SECONDS]".into()));
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = rustysonus::server::serve(args.first()) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
