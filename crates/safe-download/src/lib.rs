//! Which servers a request believes.

use std::sync::{Arc, LazyLock};

use ureq::config::ConfigBuilder;
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use ureq::typestate::AgentScope;

type Roots = Arc<Vec<Certificate<'static>>>;

/// The certificate authorities browsers agree on, so a computer with an old or broken store
/// still reaches the web.
static BUILT_IN: LazyLock<Roots> = LazyLock::new(|| Arc::new(built_in().collect()));

/// Those and the computer's own, which is where a company puts the authority its network uses.
/// Reading the store can take a moment, so it's read once, and what can't be read is left out.
static WITH_THE_COMPUTERS: LazyLock<Roots> = LazyLock::new(|| {
    let own = rustls_native_certs::load_native_certs().certs;
    Arc::new(built_in().chain(own.iter().map(|c| Certificate::from_der(c).to_owned())).collect())
});

fn built_in() -> impl Iterator<Item = Certificate<'static>> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().map(|c| Certificate::from_der(c))
}

/// The settings of a request that goes to `url` first, for the caller to add its time limits to.
/// Only `https` needs the computer's store, so a plain `http` address, often a server on this
/// computer, doesn't wait for it.
pub fn client(url: &str) -> ConfigBuilder<AgentScope> {
    let plain = url.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("http:"));
    let roots = if plain { &*BUILT_IN } else { &*WITH_THE_COMPUTERS };
    let tls = TlsConfig::builder().root_certs(RootCerts::Specific(roots.clone())).build();
    ureq::Agent::config_builder().tls_config(tls)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(url: &str) -> Roots {
        match client(url).build().tls_config().root_certs() {
            RootCerts::Specific(roots) => roots.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_computers_store_only_ever_adds() {
        let built_in: Vec<Vec<u8>> = built_in().map(|c| c.der().to_vec()).collect();
        assert!(built_in.len() > 50);
        let all = roots("https://trymollyai.com");
        assert!(all.iter().zip(&built_in).all(|(a, b)| a.der() == b) && all.len() >= built_in.len());
    }

    #[test]
    fn only_a_plain_address_goes_without_the_store() {
        for url in ["http://localhost:1", "HTTP://localhost:1"] {
            assert!(Arc::ptr_eq(&roots(url), &BUILT_IN), "{url}");
        }
        for url in ["https://a.b", "HTTPS://a.b", "", "é", "httpé"] {
            assert!(Arc::ptr_eq(&roots(url), &WITH_THE_COMPUTERS), "{url}");
        }
    }
}
