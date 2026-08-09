//! Run the DEEP research ladder against each provider and report what actually came back.
//!
//! ```text
//! ZIQPU_LIVE=1 cargo run -p agents --example deep_probe
//! ```
//!
//! The question this answers is not "does it compile" but "can a seeker who chose THIS provider
//! actually get open-web research". Until this ran, the answer for two of the three was no, silently.
use agents::{research_grounded, Reach, ResearchConfig};

fn main() {
    agents::prefs::load_saved_configuration();
    if std::env::var("ZIQPU_LIVE").is_err() {
        println!("DRY RUN — set ZIQPU_LIVE=1 to make real model + web calls.");
        return;
    }
    let choice = agents::demo_choices()
        .into_iter()
        .find(|c| c.ticker == "TSLA")
        .unwrap();

    let mut plans: Vec<(&str, ResearchConfig)> = Vec::new();
    if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
        if !k.is_empty() {
            plans.push((
                "anthropic",
                ResearchConfig {
                    base_url: "https://api.anthropic.com".into(),
                    api_key: k,
                    model: std::env::var("ZIQPU_ANTHROPIC_MODEL")
                        .unwrap_or_else(|_| "claude-opus-4-8".into()),
                    max_steps: 6,
                },
            ));
        }
    }
    if let Ok(k) = std::env::var("OPENROUTER_API_KEY") {
        if !k.is_empty() {
            plans.push((
                "openrouter",
                ResearchConfig {
                    base_url: "https://openrouter.ai/api/v1".into(),
                    api_key: k,
                    model: std::env::var("ZIQPU_OPENROUTER_MODEL")
                        .unwrap_or_else(|_| "anthropic/claude-opus-4.8".into()),
                    max_steps: 6,
                },
            ));
        }
    }
    plans.push((
        "local",
        ResearchConfig {
            max_steps: 6,
            ..ResearchConfig::local_from_env()
        },
    ));

    for (name, cfg) in plans {
        println!("\n══════════════════════════════════════════════════════════════");
        println!("{name}  —  {}  @ {}", cfg.model, cfg.base_url);
        let t = std::time::Instant::now();
        let signals = research_grounded(&choice, &cfg, true);
        let secs = t.elapsed().as_secs_f64();

        let (deep, _) = signals.items_for(Reach::Deep);
        let real = signals.has_real_signals();
        println!(
            "  took {secs:.1}s · source: {} · real signals: {real}",
            signals.source
        );
        if deep.is_empty() {
            println!("  (nothing collected)");
        }
        for item in deep.iter().take(6) {
            let one: String = item.chars().take(150).collect();
            println!("   - {one}");
        }
        if agents::trace::on() {
            println!("  --- trace ---");
            for line in agents::trace::dump()
                .lines()
                .filter(|l| l.starts_with("TOOL") || l.starts_with("TURN"))
            {
                let one: String = line.chars().take(170).collect();
                println!("  {one}");
            }
            agents::trace::clear();
        }
        let pages = deep.iter().filter(|i| i.starts_with("page (")).count();
        let news = deep.iter().filter(|i| i.starts_with("news:")).count();
        println!("  >> open-web: {news} news hit(s), {pages} page(s) READ");
    }
}
