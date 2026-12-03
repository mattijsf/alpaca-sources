// SPDX-License-Identifier: GPL-3.0-or-later

//! A source's account: whether the listener is signed in to it ([`Account`]), and what
//! the source says while the listener signs in ([`Step`]).
//!
//! A source with accounts has nothing to list or play until the listener is signed in.
//! How that is done is the source's: a page in the browser, a code typed on another
//! device. The player starts it, opens the pages the source names, shows what the source
//! says, and can stop it. What the source keeps of a sign-in it keeps itself; the player
//! never sees it.
//!
//! As lines, the parts with tabs between:
//!
//! ```text
//! account<TAB>out          nobody is signed in
//! account<TAB>in<TAB>who   somebody is, and who
//! open<TAB>address         a page for the listener's browser, while signing in
//! say<TAB>text             something to tell the listener, while signing in
//! ```
//!
//! ```
//! use alpaca_sources::{Account, Step};
//!
//! assert_eq!(Account::read("account\tin\tA Listener\n"), Account::In("A Listener".into()));
//! assert_eq!(Account::read(""), Account::None);
//! let step = Step::read("open\thttps://example.org/sign-in");
//! assert_eq!(step, Some(Step::Open("https://example.org/sign-in".into())));
//! ```

/// How the listener stands with a source's account.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Account {
    /// The source has no accounts: there is nothing to sign in to.
    #[default]
    None,
    /// Nobody is signed in: the source lists and plays nothing until somebody is.
    Out,
    /// Somebody is signed in: who, as the source names them; empty when it does not say.
    In(String),
}

impl Account {
    /// The account as a line, as [`Account::read`] reads it back; nothing for a source
    /// with no accounts.
    pub fn write(&self) -> String {
        match self {
            Account::None => String::new(),
            Account::Out => crate::line(&["account", "out"]),
            Account::In(who) => crate::line(&["account", "in", who]),
        }
    }

    /// What a source's lines say of its account: the last `account` line counts. Text
    /// with none is a source with no accounts.
    pub fn read(text: &str) -> Account {
        let mut account = Account::None;
        for line in text.lines() {
            let mut parts = line.trim_end_matches('\r').split('\t');
            match (parts.next(), parts.next()) {
                (Some("account"), Some("out")) => account = Account::Out,
                (Some("account"), Some("in")) => {
                    account = Account::In(parts.next().unwrap_or("").to_string());
                }
                _ => {}
            }
        }
        account
    }
}

/// What a source says while the listener signs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A page to open in the listener's browser: an `http` or `https` address.
    Open(String),
    /// Something to tell the listener: a code to type on that page, what is waited for.
    Say(String),
}

impl Step {
    /// The step as a line, as [`Step::read`] reads it back.
    pub fn line(&self) -> String {
        match self {
            Step::Open(address) => crate::line(&["open", address]),
            Step::Say(text) => crate::line(&["say", text]),
        }
    }

    /// The step a line says; `None` for any other line, and for a page that is not on
    /// the web ([`is_web`]).
    pub fn read(line: &str) -> Option<Step> {
        let (word, rest) = line.trim_end_matches('\r').split_once('\t')?;
        match word {
            "open" if is_web(rest) => Some(Step::Open(rest.to_string())),
            "say" if !rest.is_empty() => Some(Step::Say(rest.to_string())),
            _ => None,
        }
    }
}

/// One field a source asks the listener to fill in when signing in, such as a server
/// address, a user name, or a password.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Field {
    /// What the source knows the field by.
    pub id: String,
    /// What the listener sees beside the field.
    pub label: String,
    /// Example text shown while the field is empty.
    pub placeholder: String,
    /// Whether what is typed is hidden, as for a password.
    pub secret: bool,
    /// Initial value shown when the form opens; empty for a secret.
    pub value: String,
}

/// Whether `address` is a page on the web: `http://` or `https://` and something after
/// it, with no space or control character in it. A player opens no other address a
/// source names.
pub fn is_web(address: &str) -> bool {
    let rest = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        !rest.is_empty() && !address.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}
