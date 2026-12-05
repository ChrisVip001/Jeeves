//! Shared protocol error and wire-width helpers for assistant routes.
use jeeves_protocol::{BudgetView, ErrorObject};

pub use jeeves_protocol::errors::invalid;

pub use jeeves_protocol::errors::internal;

pub fn normalise_budget(budget: Option<&BudgetView>) -> Result<String, ErrorObject> {
    let Some(budget) = budget else {
        return Ok("{}".to_string());
    };
    if let Some((name, value)) = budget.non_positive_field() {
        return Err(invalid(format!(
            "budget {name} must be greater than 0 (got {value})"
        )));
    }
    serde_json::to_string(budget)
        .map_err(|e| invalid(format!("the budget could not be written as JSON: {e}")))
}

pub use jeeves_protocol::narrow;
