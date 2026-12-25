use masta_core::EventEnvelope;
use masta_engine::Engine;
use masta_tools::Policy;
use std::io::{self, Write};
use std::path::Path;

const POLICY_PATH: &str = "config/policy.toml";
const STORE_PATH: &str = "data/masta.db";

fn load_policy() -> Policy {
    match std::fs::read_to_string(POLICY_PATH) {
        Ok(text) => match toml::from_str::<Policy>(&text) {
            Ok(policy) => policy,
            Err(e) => {
                eprintln!("policy.toml invalide ({e}), utilisation de Policy::default()");
                Policy::default()
            }
        },
        Err(_) => Policy::default(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let question = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if question.trim().is_empty() {
        eprintln!("usage: masta \"question\"");
        std::process::exit(2);
    }

    let policy = load_policy();
    if let Some(parent) = Path::new(STORE_PATH).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let engine = Engine::open(STORE_PATH, policy)?;

    let event = EventEnvelope::from_cli_prompt(question);
    let correlation_id = event.correlation_id;

    let Some(proposal) = engine.propose(&event)? else {
        println!("aucune proposition (aucune règle ne correspond)");
        return Ok(());
    };

    println!("proposition: {:?}", proposal.tool);
    println!("args: {}", serde_json::to_string(&proposal.args)?);
    println!("risk_level: {:?}", proposal.risk_level);
    println!("rationale: {}", proposal.rationale);

    print!("exécuter ? [y/N] ");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let approved = matches!(input.trim().to_lowercase().as_str(), "y" | "oui");

    let receipt = engine.execute_proposal(&proposal, approved)?;

    println!("status: {:?}", receipt.status);
    println!("summary: {}", receipt.summary);
    println!("duration_ms: {}", receipt.duration_ms);
    println!("correlation_id: {correlation_id}");

    Ok(())
}
