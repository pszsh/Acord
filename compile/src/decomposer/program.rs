use acord_core::eval::{evaluate_document_with_interp, DocumentResult};
use acord_core::interp::Interpreter;
use acord_scion::LoadedShim;

use super::DocumentLayer;

pub fn run_cord(interp: &mut Interpreter, text: &str) -> Result<DocumentResult, String> {
    run_with_shim(interp, text, None)
}

pub fn run_with_shim(interp: &mut Interpreter, text: &str, shim: Option<&LoadedShim>) -> Result<DocumentResult, String> {
    let source = acord_core::doc::cordial_source_with(text, |line| interp.classify_line(line));
    DocumentLayer::new(&source, shim).apply(interp)?;
    Ok(evaluate_document_with_interp(interp, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::eval::evaluate_document;

    fn printed(result: &DocumentResult) -> Vec<(usize, String)> {
        result.results.iter().map(|r| (r.line, r.result.clone())).collect()
    }

    const SQUARES: &str = "fn sq(x) {\n    return x * x\n}\n/= sq(3)\n/= sq";

    #[test]
    fn a_cord_runs_with_its_definitions_compiled() {
        let ran = run_cord(&mut Interpreter::new(), SQUARES).expect("the cord runs");
        let compiled_page = "fn sq(x) -> value\n\nCompiled by Cranelift.\n\nArguments\n  x  a64\n\nReturns\n  a64".to_string();
        assert_eq!(printed(&ran), vec![(3, "9".to_string()), (4, compiled_page)]);
        let interpreted = evaluate_document(SQUARES);
        let interpreted_page = "fn sq(x) -> value\n\nArguments\n  x  any\n\nReturns\n  any".to_string();
        assert_eq!(printed(&interpreted), vec![(3, "9".to_string()), (4, interpreted_page)]);
    }
}
