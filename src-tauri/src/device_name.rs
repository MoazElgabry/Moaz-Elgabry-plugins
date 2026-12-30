use std::process::Command;

pub fn default_device_name() -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Some(name) = command_name("/usr/sbin/scutil", &["--get", "ComputerName"]) {
        return Some(name);
    }

    #[cfg(target_os = "windows")]
    let candidates = [
        std::env::var("COMPUTERNAME").ok(),
        std::env::var("HOSTNAME").ok(),
    ];
    #[cfg(not(target_os = "windows"))]
    let candidates = [std::env::var("HOSTNAME").ok()];

    candidates
        .into_iter()
        .flatten()
        .find_map(|name| normalize_name(&name))
        .or_else(|| command_name("hostname", &[]))
}

fn command_name(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8(output.stdout).ok()?;
    normalize_name(&name)
}

fn normalize_name(value: &str) -> Option<String> {
    let name: String = value
        .trim()
        .chars()
        .filter(|&character| !is_invalid_character(character))
        .take(100)
        .collect();
    (!name.is_empty()).then_some(name)
}

pub fn is_invalid_character(character: char) -> bool {
    character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_names_are_bounded_and_control_free() {
        let name = normalize_name(&format!("  {}\n  ", "é".repeat(101))).unwrap();
        assert_eq!(name.chars().count(), 100);
        assert!(!name.chars().any(char::is_control));
    }
}
