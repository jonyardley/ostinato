//! Checking what `osti guard sandbox-settings` printed before a session is
//! started with it (docs/guards.md, "Starting a session").

use std::process::ExitStatus;

use serde_json::Value;

/// Why the printed value cannot start a session. Each refuses the start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SandboxError {
    /// The command failed, or a signal stopped it.
    #[error("osti guard sandbox-settings failed ({0})")]
    Failed(ExitStatus),
    /// The output is not UTF-8 text.
    #[error("osti guard sandbox-settings printed something that is not UTF-8 text")]
    NotUtf8,
    /// The command printed nothing but white space.
    #[error("osti guard sandbox-settings printed nothing")]
    Empty,
    /// The output is not JSON.
    #[error("osti guard sandbox-settings printed something that is not JSON: {0}")]
    NotJson(#[source] serde_json::Error),
    /// The output is a JSON array.
    #[error("osti guard sandbox-settings printed a JSON array, not one object")]
    Array,
    /// The output is a JSON string, number, boolean or null.
    #[error("osti guard sandbox-settings printed a single JSON value, not one object")]
    Scalar,
    /// More than one JSON value.
    #[error("osti guard sandbox-settings printed more than one JSON value")]
    Several,
    /// One JSON value, then text that is not JSON.
    #[error("osti guard sandbox-settings printed text after its JSON")]
    Trailing,
    /// One object, but with no `sandbox` object in it.
    #[error("osti guard sandbox-settings printed no sandbox object")]
    NoSandbox,
}

/// A checked `--settings` value. Only [`sandbox_value`] makes one, so it
/// cannot be confused with other text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxValue(String);

impl SandboxValue {
    /// The value, as `osti guard sandbox-settings` printed it, trimmed.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The `--settings` value from `osti guard sandbox-settings`'s exit status
/// and standard output: the output, trimmed, when the command succeeded and
/// printed exactly one JSON object with a `sandbox` object in it.
///
/// # Errors
///
/// A [`SandboxError`] for a failed command or any other output.
pub fn sandbox_value(status: ExitStatus, stdout: &[u8]) -> Result<SandboxValue, SandboxError> {
    if !status.success() {
        return Err(SandboxError::Failed(status));
    }
    let text = std::str::from_utf8(stdout)
        .map_err(|_| SandboxError::NotUtf8)?
        .trim();
    if text.is_empty() {
        return Err(SandboxError::Empty);
    }
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    let first = match values.next() {
        Some(Ok(value)) => value,
        Some(Err(err)) => return Err(SandboxError::NotJson(err)),
        None => return Err(SandboxError::Empty),
    };
    match values.next() {
        None => {}
        Some(Ok(_)) => return Err(SandboxError::Several),
        Some(Err(_)) => return Err(SandboxError::Trailing),
    }
    match first {
        Value::Object(fields) if fields.get("sandbox").is_some_and(Value::is_object) => {
            Ok(SandboxValue(text.to_owned()))
        }
        Value::Object(_) => Err(SandboxError::NoSandbox),
        Value::Array(_) => Err(SandboxError::Array),
        _ => Err(SandboxError::Scalar),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    fn ok() -> ExitStatus {
        ExitStatus::from_raw(0)
    }

    #[test]
    fn one_object_is_the_value_trimmed() {
        let out = b"{\"disableAllHooks\":false,\"sandbox\":{}}\n";
        assert_eq!(
            sandbox_value(ok(), out).unwrap().as_str(),
            "{\"disableAllHooks\":false,\"sandbox\":{}}"
        );
    }

    #[test]
    fn a_non_zero_exit_is_refused_even_with_an_object() {
        let code_one = ExitStatus::from_raw(256);
        assert!(matches!(
            sandbox_value(code_one, b"{}"),
            Err(SandboxError::Failed(_))
        ));
    }

    #[test]
    fn a_signal_is_refused() {
        let killed = ExitStatus::from_raw(9);
        assert!(matches!(
            sandbox_value(killed, b"{}"),
            Err(SandboxError::Failed(_))
        ));
    }

    #[test]
    fn output_that_is_not_utf8_is_refused() {
        assert!(matches!(
            sandbox_value(ok(), b"{\"a\":\"\xff\"}"),
            Err(SandboxError::NotUtf8)
        ));
    }

    #[test]
    fn empty_or_blank_output_is_refused() {
        for out in [&b""[..], b" \n\t\n"] {
            assert!(matches!(sandbox_value(ok(), out), Err(SandboxError::Empty)));
        }
    }

    #[test]
    fn text_that_is_not_json_is_refused() {
        assert!(matches!(
            sandbox_value(ok(), b"run osti guard install first"),
            Err(SandboxError::NotJson(_))
        ));
        assert!(matches!(
            sandbox_value(ok(), b"{\"sandbox\":"),
            Err(SandboxError::NotJson(_))
        ));
    }

    #[test]
    fn an_object_with_no_sandbox_object_is_refused() {
        for out in [
            &b"{}"[..],
            b"{\"x\":1}",
            b"{\"sandbox\":true}",
            b"{\"sandbox\":[]}",
            b"{\"hooks\":{\"sandbox\":{}}}",
        ] {
            assert!(matches!(
                sandbox_value(ok(), out),
                Err(SandboxError::NoSandbox)
            ));
        }
    }

    #[test]
    fn an_array_is_refused() {
        assert!(matches!(
            sandbox_value(ok(), b"[{}]"),
            Err(SandboxError::Array)
        ));
    }

    #[test]
    fn a_scalar_is_refused() {
        for out in [&b"\"{}\""[..], b"1", b"true", b"null"] {
            assert!(matches!(
                sandbox_value(ok(), out),
                Err(SandboxError::Scalar)
            ));
        }
    }

    #[test]
    fn two_values_are_refused() {
        for out in [&b"{} {}"[..], b"{}\n{}", b"{}{}", b"{}[1]"] {
            assert!(matches!(
                sandbox_value(ok(), out),
                Err(SandboxError::Several)
            ));
        }
    }

    #[test]
    fn trailing_text_is_refused() {
        for out in [&b"{} done"[..], b"{}\nwarning: x", b"{}}"] {
            assert!(matches!(
                sandbox_value(ok(), out),
                Err(SandboxError::Trailing)
            ));
        }
    }
}
