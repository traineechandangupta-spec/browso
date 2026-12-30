#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordEntry {
    pub url: String,
    pub username: String,
    pub password: String,
}

pub fn parse_password_csv(csv: &str) -> Vec<PasswordEntry> {
    let mut out = Vec::new();
    for (idx, line) in csv.lines().enumerate() {
        if idx == 0 && line.to_ascii_lowercase().contains("url") {
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(|s| s.trim().trim_matches('"')).collect();
        if cols.len() >= 3 && !cols[0].is_empty() {
            out.push(PasswordEntry {
                url: cols[0].to_string(),
                username: cols[1].to_string(),
                password: cols[2].to_string(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_csv_rows() {
        let rows = parse_password_csv("url,username,password\nhttps://a.test,alice,secret\n");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].username, "alice");
    }
}
