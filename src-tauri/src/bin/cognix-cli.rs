//! Headless Cognix: `cognix-cli [--swarm|--council] [--auto|--plan] [--model M] [-C dir] "prompt"`

#[tokio::main]
async fn main() {
    let mut mode = "agent".to_string();
    let mut perm = None;
    let mut model = None;
    let mut dir = std::env::current_dir().unwrap();
    let mut prompt = vec![];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--swarm" => mode = "swarm".into(),
            "--council" => mode = "council".into(),
            "--auto" => perm = Some("auto".to_string()),
            "--plan" => perm = Some("plan".to_string()),
            "--model" | "-m" => model = args.next(),
            "-C" => dir = args.next().map(Into::into).unwrap_or(dir),
            "-h" | "--help" => {
                println!("cognix-cli [--swarm|--council] [--auto|--plan] [-m model] [-C dir] \"prompt\"");
                return;
            }
            _ => prompt.push(a),
        }
    }
    if prompt.is_empty() {
        eprintln!("usage: cognix-cli [--swarm|--council] [--auto|--plan] [-m model] [-C dir] \"prompt\"");
        std::process::exit(2);
    }
    let dir = std::fs::canonicalize(dir).expect("workspace");
    std::process::exit(cognix_lib::headless(prompt.join(" "), mode, dir, perm, model).await);
}
