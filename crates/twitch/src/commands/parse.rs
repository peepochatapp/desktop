use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedSlashCommand {
    pub name: String,
    pub raw_args: String,
}

pub fn parse_slash_command(input: &str) -> Option<ParsedSlashCommand> {
    let trimmed = input.trim();
    let without_slash = trimmed.strip_prefix('/')?;
    match without_slash.find(' ') {
        None => Some(ParsedSlashCommand {
            name: without_slash.to_lowercase(),
            raw_args: String::new(),
        }),
        Some(space_index) => Some(ParsedSlashCommand {
            name: without_slash[..space_index].to_lowercase(),
            raw_args: without_slash[space_index + 1..].trim().to_string(),
        }),
    }
}

pub fn split_first_token(value: &str) -> (&str, &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return ("", "");
    }
    match trimmed.find(' ') {
        None => (trimmed, ""),
        Some(space_index) => (&trimmed[..space_index], trimmed[space_index + 1..].trim()),
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn parses_slash_commands() {
        assert_eq!(parse_slash_command("hello"), None);
        assert_eq!(parse_slash_command(""), None);
        assert_eq!(parse_slash_command(" hi /ban"), None);

        assert_eq!(
            parse_slash_command("  /BAN  someone   spamming "),
            Some(ParsedSlashCommand {
                name: "ban".to_string(),
                raw_args: "someone   spamming".to_string(),
            })
        );
        assert_eq!(
            parse_slash_command("/Clear"),
            Some(ParsedSlashCommand {
                name: "clear".to_string(),
                raw_args: String::new(),
            })
        );
        assert_eq!(
            parse_slash_command("/"),
            Some(ParsedSlashCommand {
                name: String::new(),
                raw_args: String::new(),
            })
        );
    }

    #[test]
    fn splits_first_token() {
        assert_eq!(
            split_first_token(" user  10m reason "),
            ("user", "10m reason")
        );
        assert_eq!(split_first_token("user"), ("user", ""));
        assert_eq!(split_first_token("   "), ("", ""));
    }
}
