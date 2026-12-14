//! Turns `validator` errors into one message naming each failing field and
//! constraint, shown to the user as is.

use validator::{ValidationErrors, ValidationErrorsKind};

/// `errors` as `field: constraint` lines joined by `; `, fields sorted, so
/// the message is stable.
pub fn describe(errors: &ValidationErrors) -> String {
    let mut messages: Vec<String> = errors
        .errors()
        .iter()
        .flat_map(|(field, kind)| match kind {
            ValidationErrorsKind::Field(errors) => errors
                .iter()
                .map(|error| format!("{field}: {}", describe_one(error)))
                .collect::<Vec<_>>(),
            ValidationErrorsKind::Struct(nested) => vec![format!("{field}: {}", describe(nested))],
            ValidationErrorsKind::List(items) => items
                .iter()
                .map(|(index, nested)| format!("{field}[{index}]: {}", describe(nested)))
                .collect(),
        })
        .collect();
    messages.sort();
    messages.join("; ")
}

fn describe_one(error: &validator::ValidationError) -> String {
    if let Some(message) = &error.message {
        return message.to_string();
    }
    let param = |name: &str| error.params.get(name).map(|value| value.to_string());
    match error.code.as_ref() {
        "length" => match (param("min"), param("max")) {
            (Some(min), Some(max)) => format!("must be {min} to {max} characters long"),
            (Some(min), None) => format!("must be at least {min} characters long"),
            (None, Some(max)) => format!("must be at most {max} characters long"),
            (None, None) => "has an invalid length".to_string(),
        },
        code => format!("is invalid ({code})"),
    }
}

#[cfg(test)]
mod tests {
    use validator::Validate;

    use super::*;

    #[derive(Validate)]
    struct Input {
        #[validate(length(min = 3, max = 5))]
        name: String,
        #[validate(length(max = 2))]
        tag: String,
    }

    #[test]
    fn names_every_failing_field_and_constraint() {
        let errors = Input {
            name: "ab".to_string(),
            tag: "abc".to_string(),
        }
        .validate()
        .unwrap_err();

        assert_eq!(
            describe(&errors),
            "name: must be 3 to 5 characters long; tag: must be at most 2 characters long"
        );
    }
}
