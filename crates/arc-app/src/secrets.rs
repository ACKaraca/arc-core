//! Secrets the user gives the application, such as a model provider's API key (CORE-APP-023):
//! kept in the operating system's credential store, or in memory until the application closes
//! where there is none. A secret is bound to the address it was given for and is never written
//! to settings, documents, logs or error messages.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use arc_base::{Error, Result};
pub use keyring_core::CredentialStore;
use keyring_core::{Entry, Error as StoreError};

use crate::error::codes;

/// A secret, which printing does not show.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The secret itself, to send to the address it belongs to.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The last four characters, to show which secret is kept; empty for a secret so short that
    /// they would be half of it.
    #[must_use]
    pub fn ending(&self) -> &str {
        match self.0.char_indices().rev().nth(3) {
            Some((at, _)) if self.0.chars().count() >= 8 => &self.0[at..],
            _ => "",
        }
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Where [`Secrets::set`] put a secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// In the operating system's credential store.
    Store,
    /// In memory, until the application closes.
    Session,
}

/// The secrets of one product.
pub struct Secrets {
    service: String,
    store: Option<Arc<CredentialStore>>,
    /// What the platform's own store is asked for with each credential.
    modifiers: Option<HashMap<&'static str, &'static str>>,
    session: HashMap<String, Secret>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets")
            .field("service", &self.service)
            .field("store", &self.store.is_some())
            .finish_non_exhaustive()
    }
}

impl Secrets {
    /// The secrets of `service` (the product identifier): in the Credential Manager of this
    /// machine only on Windows. Elsewhere, and without it, secrets last for the session.
    #[must_use]
    pub fn new(service: &str) -> Self {
        let mut secrets = Self::with_store(service, platform_store());
        // Windows would otherwise let the credential roam with the user's profile.
        secrets.modifiers = cfg!(windows).then(|| HashMap::from([("persistence", "local")]));
        secrets
    }

    /// The secrets of `service` in `store`, or for the session only when there is none.
    #[must_use]
    pub fn with_store(service: &str, store: Option<Arc<CredentialStore>>) -> Self {
        Self {
            service: service.to_owned(),
            store,
            modifiers: None,
            session: HashMap::new(),
        }
    }

    /// False when no credential store is available, so that secrets last for the session.
    #[must_use]
    pub fn persists(&self) -> bool {
        self.store.is_some()
    }

    /// Keeps `secret` for `address`, replacing the one kept for it. When the store refuses it
    /// (locked, or the secret is longer than it takes) it is kept for the session.
    ///
    /// # Errors
    ///
    /// `app.secrets.invalid` for an empty address or secret.
    pub fn set(&mut self, address: &str, secret: Secret) -> Result<Kept> {
        let account = account(address)?;
        if secret.expose().is_empty() {
            return Err(Error::new(codes::SECRET_INVALID));
        }
        let entry = self.entry(account).ok().flatten();
        if let Some(entry) = &entry {
            if entry.set_password(secret.expose()).is_ok() {
                self.session.remove(account);
                return Ok(Kept::Store);
            }
            // An older secret must not come back at the next start; it may not exist.
            let _ = entry.delete_credential();
        }
        self.session.insert(account.to_owned(), secret);
        Ok(Kept::Session)
    }

    /// The secret kept for exactly `address`.
    ///
    /// # Errors
    ///
    /// `app.secrets.invalid` for an empty address; `app.secrets.store` when the store cannot be
    /// read.
    pub fn get(&self, address: &str) -> Result<Option<Secret>> {
        let account = account(address)?;
        if let Some(secret) = self.session.get(account) {
            return Ok(Some(secret.clone()));
        }
        let Some(entry) = self.entry(account)? else {
            return Ok(None);
        };
        match entry.get_password() {
            Ok(text) => Ok(Some(Secret(text))),
            Err(StoreError::NoEntry) => Ok(None),
            // The store's own error can carry the secret's bytes, so it is not passed on.
            Err(_) => Err(Error::new(codes::SECRET_STORE)),
        }
    }

    /// Removes the secret of `address`, if there is one.
    ///
    /// # Errors
    ///
    /// `app.secrets.invalid` for an empty address; `app.secrets.store` when the store cannot
    /// remove it.
    pub fn remove(&mut self, address: &str) -> Result<()> {
        let account = account(address)?;
        self.session.remove(account);
        let Some(entry) = self.entry(account)? else {
            return Ok(());
        };
        match entry.delete_credential() {
            Ok(()) | Err(StoreError::NoEntry) => Ok(()),
            Err(_) => Err(Error::new(codes::SECRET_STORE)),
        }
    }

    // shortcut: the store is called on the caller's thread, and a locked keyring may ask the user
    // to unlock it there; move to a worker if that stalls frames.
    fn entry(&self, account: &str) -> Result<Option<Entry>> {
        let Some(store) = &self.store else {
            return Ok(None);
        };
        store
            .build(&self.service, account, self.modifiers.as_ref())
            .map(Some)
            .map_err(|_| Error::new(codes::SECRET_STORE))
    }
}

/// An address without surrounding space and trailing slashes: one secret per provider address.
fn account(address: &str) -> Result<&str> {
    let account = address.trim().trim_end_matches('/');
    if account.is_empty() {
        return Err(Error::new(codes::SECRET_INVALID));
    }
    Ok(account)
}

fn platform_store() -> Option<Arc<CredentialStore>> {
    #[cfg(windows)]
    {
        let store = windows_native_keyring_store::Store::new().ok()?;
        Some(store)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn memory() -> Arc<CredentialStore> {
        keyring_core::mock::Store::new().unwrap()
    }

    #[test]
    fn a_key_is_bound_to_its_address_and_never_printed() {
        let store = memory();
        let mut secrets = Secrets::with_store("test", Some(store.clone()));
        let kept = secrets.set("https://one.example/v1/", Secret::new("s3cr3t-value"));
        assert_eq!(kept.unwrap(), Kept::Store);
        assert_eq!(secrets.get("https://two.example/v1").unwrap(), None);
        // The next start reads it from the store.
        let mut secrets = Secrets::with_store("test", Some(store));
        let found = secrets.get("https://one.example/v1").unwrap().unwrap();
        assert_eq!(found.expose(), "s3cr3t-value");
        assert!(!format!("{found:?} {secrets:?}").contains("s3cr3t"));
        secrets.remove("https://one.example/v1").unwrap();
        assert_eq!(secrets.get("https://one.example/v1").unwrap(), None);
    }

    #[test]
    fn without_a_store_a_key_lasts_for_the_session() {
        assert_eq!(Secret::new("s3cr3t-value").ending(), "alue");
        assert_eq!(Secret::new("short").ending(), "");
        let mut secrets = Secrets::with_store("test", None);
        assert!(!secrets.persists());
        let kept = secrets.set("https://one.example", Secret::new("key"));
        assert_eq!(kept.unwrap(), Kept::Session);
        assert!(secrets.get("https://one.example").unwrap().is_some());
        assert_eq!(
            secrets.set(" / ", Secret::new("key")).unwrap_err().code(),
            "app.secrets.invalid"
        );
        secrets.remove("https://one.example").unwrap();
        assert_eq!(secrets.get("https://one.example").unwrap(), None);
    }
}
