//! Shared protocol error and wire-width helpers for assistant routes.
use jeeves_protocol::{BudgetView, ErrorObject, codes};

pub fn invalid(message: impl ToString) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: message.to_string(),
        data: None,
    }
}

pub fn internal(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: error.to_string(),
        data: None,
    }
}

pub fn normalise_budget(budget: Option<&BudgetView>) -> Result<String, ErrorObject> {
    let Some(budget) = budget else {
        return Ok("{}".to_string());
    };
    for (name, value) in [
        ("wallMs", budget.wall_ms),
        ("tokens", budget.tokens),
        ("tools", budget.tools),
    ] {
        if let Some(value) = value
            && value <= 0
        {
            return Err(invalid(format!(
                "budget {name} must be greater than 0 (got {value})"
            )));
        }
    }
    serde_json::to_string(budget)
        .map_err(|e| invalid(format!("the budget could not be written as JSON: {e}")))
}

pub fn narrow(value: i64) -> i32 {
    value.clamp(0, i32::MAX as i64) as i32
}
