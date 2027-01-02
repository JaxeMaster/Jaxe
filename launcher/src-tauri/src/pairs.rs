//! A PowerShell table with text in it: names without regard to case, in the order they were added.

/// The engine's switches (`$l.Env`) and the game's settings (`$l.Game`) of a launch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pairs(Vec<(String, String)>);

impl Pairs {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    }

    /// The value, "" when there is none: how PowerShell compares a missing one.
    pub fn text(&self, name: &str) -> &str {
        self.get(name).unwrap_or("")
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn set(&mut self, name: &str, value: impl ToString) {
        let value = value.to_string();
        match self
            .0
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            Some((_, slot)) => *slot = value,
            None => self.0.push((name.to_owned(), value)),
        }
    }

    pub fn remove(&mut self, name: &str) -> Option<String> {
        let at = self
            .0
            .iter()
            .position(|(n, _)| n.eq_ignore_ascii_case(name))?;
        Some(self.0.remove(at).1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<N: Into<String>, V: Into<String>> FromIterator<(N, V)> for Pairs {
    fn from_iter<I: IntoIterator<Item = (N, V)>>(list: I) -> Self {
        let mut pairs = Self::default();
        for (name, value) in list {
            pairs.set(&name.into(), value.into());
        }
        pairs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_whatever_their_case_and_keep_their_place() {
        let mut env = Pairs::from_iter([("JAXE_A", "1"), ("JAXE_B", "2")]);
        env.set("jaxe_a", 3);
        assert_eq!(
            env.iter().collect::<Vec<_>>(),
            [("JAXE_A", "3"), ("JAXE_B", "2")]
        );
        assert_eq!(env.remove("Jaxe_B").as_deref(), Some("2"));
        assert!(!env.contains("JAXE_B") && env.text("JAXE_B").is_empty());
    }
}
