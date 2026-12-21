//! Evidence-only oracle harness (Wave B-2): reads oracle-cases.json,
//! calls the REAL orderix_core::finance_math::compute_line_tax, emits
//! oracle-rust-output.json for 04_zero_variance_financial_oracle.py.
//! Usage: cargo run -p orderix-core --example oracle_harness -- <cases> <out>
use orderix_core::finance_math::compute_line_tax;
use serde::Deserialize;
use std::process::ExitCode;

#[derive(Deserialize)]
struct Case {
    id: String,
    quantity: f64,
    unit_price: f64,
    discount: f64,
    rate_percent: f64,
    inclusive: bool,
}

fn run(cases_path: &str, out_path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let raw = std::fs::read_to_string(cases_path)?;
    let cases: Vec<Case> = serde_json::from_str(&raw)?;
    let mut out_cases = Vec::with_capacity(cases.len());
    for c in &cases {
        let r = compute_line_tax(
            c.quantity,
            c.unit_price,
            c.discount,
            c.rate_percent,
            c.inclusive,
        );
        out_cases.push(serde_json::json!({
            "id": c.id,
            "quantity": c.quantity,
            "unit_price": c.unit_price,
            "discount": c.discount,
            "rate_percent": c.rate_percent,
            "inclusive": c.inclusive,
            "actual_net": format!("{:.2}", r.net_amount),
            "actual_tax": format!("{:.2}", r.tax_amount),
            "actual_gross": format!("{:.2}", r.gross_amount),
        }));
    }
    let doc = serde_json::json!({"cases": out_cases, "journals": []});
    std::fs::write(out_path, serde_json::to_string_pretty(&doc)?)?;
    println!("wrote {} cases -> {}", cases.len(), out_path);
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: oracle_harness <cases.json> <out.json>");
        return ExitCode::FAILURE;
    }
    match run(&args[1], &args[2]) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("oracle_harness failed: {e}");
            ExitCode::FAILURE
        }
    }
}
