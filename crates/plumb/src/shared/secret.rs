//! Secret references: the deployment configuration names where a secret lives, never its value.

/// Read the secret a reference names. Only `file:<path>` exists today; a vault or a cloud
/// secret manager comes behind the same reference (Q16).
pub fn resolve(reference: &str) -> Result<String, String> {
    match reference.split_once(':') {
        Some(("file", path)) => std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read the secret at {path}: {e}")),
        _ => Err("a secret reference must be file:<path>".to_string()),
    }
}
