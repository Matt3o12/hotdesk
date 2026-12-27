//! What is known about Antigravity's login and its server before a session.

use std::ffi::OsString;

use hotdesk_agent_account::{Account, Address, Api, is_local};

use crate::{Provider, Section, variables};

/// The server of the Gemini API, which Antigravity uses with a key
const KEY_SERVER: &str = "generativelanguage.googleapis.com";

/// The server that Antigravity uses with the login of a Google account
pub fn usual_address() -> Address {
    address("cloudcode-pa.googleapis.com")
}

fn address(host: &str) -> Address {
    Address {
        host: host.to_owned(),
        port: 443,
    }
}

impl Section {
    /// `variables` are all of the session. Nothing if the settings are not known, because they decide which login
    /// counts.
    pub fn account(&self, variables: &[(String, OsString)]) -> Option<Account> {
        let get = |name: &str| {
            let mut variables = variables.iter();
            let found = variables.find(|(other, value)| other == name && !value.is_empty());
            found.map(|(_, value)| value.to_string_lossy())
        };
        let at = |url: &str| {
            if is_local(url) {
                Api::InVm
            } else {
                Api::from_url(url)
            }
        };
        let account = |has_login, api| Some(Account { has_login, api });
        match self.provider {
            Provider::Unknown => None,
            Provider::Key => account(
                get(variables::KEY).is_some(),
                get(variables::BASE_URL)
                    .map_or_else(|| Api::At(address(KEY_SERVER)), |url| at(&url)),
            ),
            Provider::Usual => {
                if let Some(url) = get(variables::GATEWAY_URL) {
                    // Some need no key.
                    account(true, at(&url))
                } else if get(variables::CLOUD)
                    .is_some_and(|value| variables::is_on(value.as_ref().as_ref()))
                {
                    account(false, Api::Cloud)
                } else {
                    account(self.has_token, Api::Usual)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(provider: Provider, has_token: bool, variables: &[(&str, &str)]) -> Option<Account> {
        let section = Section {
            provider,
            has_token,
            ..Section::default()
        };
        let variables = variables.iter();
        let variables = variables.map(|(name, value)| ((*name).to_owned(), value.into()));
        section.account(&variables.collect::<Vec<_>>())
    }

    #[test]
    fn the_settings_decide_which_login_counts() {
        let key = [("GEMINI_API_KEY", "x")];
        let has_login = |provider, has_token, variables: &[_]| {
            account(provider, has_token, variables).unwrap().has_login
        };
        assert!(has_login(Provider::Key, false, &key));
        assert!(!has_login(Provider::Key, true, &[]));
        assert!(!has_login(Provider::Key, true, &[("GEMINI_API_KEY", "")]));
        assert!(!has_login(Provider::Usual, false, &key));
        assert!(has_login(Provider::Usual, true, &[]));
        assert_eq!(account(Provider::Unknown, true, &key), None);
    }

    #[test]
    fn the_server_depends_on_the_login() {
        let api = |provider, variables: &[_]| account(provider, false, variables).unwrap().api;
        let at = |url| Api::At(Address::from_url(url).unwrap());
        let url = [("GOOGLE_GEMINI_BASE_URL", "http://a:1")];
        assert_eq!(api(Provider::Key, &url), at("http://a:1"));
        assert_eq!(api(Provider::Usual, &url), Api::Usual);
        assert_eq!(
            api(Provider::Key, &[]),
            at("https://generativelanguage.googleapis.com")
        );
        let local = [("GOOGLE_GEMINI_BASE_URL", "http://localhost:1")];
        assert_eq!(api(Provider::Key, &local), Api::InVm);
        let cloud = ("AGY_ADC_AUTH", "true");
        assert_eq!(api(Provider::Usual, &[cloud]), Api::Cloud);
        let gateway = [cloud, ("AGY_LLM_GATEWAY_URL", "https://b")];
        assert_eq!(api(Provider::Usual, &gateway), at("https://b"));
    }
}
