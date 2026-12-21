// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::sync::Arc;

use gettextrs::gettext;

use crate::{AuthBroker, BoxFuture, Connection, ErrorKind, Provider, ProviderId, Uri, VcError};

/// Finds the provider for a connection address.
#[derive(Default)]
pub struct ProviderRegistry {
    providers: Vec<Arc<dyn Provider>>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// # Panics
    ///
    /// If another provider already has the same ID or one of the schemes,
    /// because that is a mistake in the app.
    pub fn register(&mut self, provider: Arc<dyn Provider>) {
        for other in &self.providers {
            assert_ne!(other.id(), provider.id(), "provider registered twice");
            for scheme in provider.schemes() {
                assert!(
                    !other.schemes().contains(scheme),
                    "{} and {} both handle {scheme}://",
                    other.id(),
                    provider.id()
                );
            }
        }
        self.providers.push(provider);
    }

    pub fn provider(&self, id: ProviderId) -> Option<&Arc<dyn Provider>> {
        self.providers.iter().find(|provider| provider.id() == id)
    }

    pub fn provider_for(&self, uri: &Uri) -> Result<&Arc<dyn Provider>, VcError> {
        self.providers
            .iter()
            .find(|provider| provider.schemes().contains(&uri.scheme()))
            .ok_or_else(|| {
                VcError::new(
                    ErrorKind::UnknownScheme,
                    gettext("No provider for {scheme}://").replace("{scheme}", uri.scheme()),
                )
            })
    }

    pub fn connect(
        &self,
        uri: &Uri,
        auth: AuthBroker,
    ) -> BoxFuture<'static, Result<Arc<dyn Connection>, VcError>> {
        match self.provider_for(uri) {
            Ok(provider) => provider.connect(uri, auth),
            Err(error) => Box::pin(std::future::ready(Err(error))),
        }
    }
}
