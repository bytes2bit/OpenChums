//! PLAN §1.3 commit-message convention.

pub fn check_message(message: &str) -> Result<String, String> {
    let subject = message.split('\n').next().unwrap_or_default().trim_end();
    if subject.starts_with("Merge ") {
        return Ok("(merge)".into());
    }
    let re = regex::Regex::new(
        r"^(feat|fix|test|docs|chore|refactor)\(([a-z0-9][a-z0-9,/-]*)\): (\S.*) \[(S-[0-9]{3}[a-z]?)\]$",
    )
    .unwrap();
    let captures = re
        .captures(subject)
        .ok_or("subject must match <type>(<scope>): <summary> [S-nnn]")?;
    let ids = regex::Regex::new(r"\bS-[0-9]{3}[a-z]?\b").unwrap();
    if ids.find_iter(subject).count() != 1 {
        return Err("subject must cite exactly one step ID".into());
    }
    Ok(captures[4].into())
}

pub fn check_args(root: &std::path::Path, args: &[String]) -> Result<(), String> {
    if args.len() == 2 && args[0] == "--file" {
        return check_message(&std::fs::read_to_string(&args[1]).map_err(|e| e.to_string())?).map(|_| ());
    }
    if args.len() > 1 || args.first().is_some_and(|arg| arg.starts_with('-')) {
        return Err("usage: cargo xtask check-commits [<range>] [--file <msg>]".into());
    }
    let range = args.first().map_or("HEAD", String::as_str);
    let output = std::process::Command::new("git")
        .args(["log", "--format=%H", "--end-of-options", range, "--"])
        .current_dir(root)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let mut errors = Vec::new();
    for hash in String::from_utf8_lossy(&output.stdout).lines() {
        let message = std::process::Command::new("git")
            .args(["show", "--no-patch", "--format=%B", hash])
            .current_dir(root)
            .output()
            .map_err(|e| e.to_string())?;
        if !message.status.success() {
            return Err("could not read commit message".into());
        }
        if let Err(error) = check_message(&String::from_utf8_lossy(&message.stdout)) {
            errors.push(format!("{hash}: {error}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_repeated_same_step_id() {
        assert!(check_message("feat(core): repeat S-013 [S-013]").is_err());
        assert!(check_message("feat(core): unicode digits [S-٠١٣]").is_err());
    }
    #[test]
    fn accepts_step_sub_id_and_multi_scope() {
        assert_eq!(
            check_message("feat(core): task state machine [S-013]\n\nWhy. INV-09").unwrap(),
            "S-013"
        );
        assert_eq!(
            check_message("fix(store): groundwork [S-041a]").unwrap(),
            "S-041a"
        );
        assert_eq!(
            check_message("feat(protocol,core): skeletons [S-005]").unwrap(),
            "S-005"
        );
        assert_eq!(check_message("Merge branch 'feature'").unwrap(), "(merge)");
    }
    #[test]
    fn rejects_missing_two_steps_unknown_type_and_missing_scope() {
        for subject in [
            "feat(core): no step",
            "feat(core): merges S-013 and [S-014]",
            "wip(core): thing [S-013]",
            "feat: thing [S-013]",
        ] {
            assert!(check_message(subject).is_err(), "{subject}");
        }
    }
}
