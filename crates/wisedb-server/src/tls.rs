//! TLS (rustls, tonic ke zariye): server ek certificate + key dikhata hai, clients/peers ek CA se use verify karte hain.
//!
//! **Kyun:** token auth akela plaintext channel par token aur data sniff hone se nahi bachata. TLS channel encrypt karta hai
//! aur client ko pakka karta hai ki wo asli server se baat kar raha hai.
//! **mTLS (peer port):** server ek CA se **client ka certificate bhi maangta hai** (`client_ca_root`), aur bina valid client
//! certificate ke handshake hi fail. Peer port par nodes ki pehchaan yahi certificate hai (token nahi).
//! Certificate ka naam/IP (SAN) wahi hona chahiye jis address se connect karte ho.

use std::path::Path;

use tonic::transport::{Certificate, ClientTlsConfig, Identity, ServerTlsConfig};

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Server ki TLS config: `cert` (PEM chain) aur `key` (PEM private key) file se.
pub fn server_config(cert: &Path, key: &Path) -> Result<ServerTlsConfig, String> {
    let identity = Identity::from_pem(read(cert)?, read(key)?);
    Ok(ServerTlsConfig::new().identity(identity))
}

/// Client/peer ki TLS config: server ka certificate `ca` (PEM) se verify hoga.
pub fn client_config(ca: &Path) -> Result<ClientTlsConfig, String> {
    Ok(ClientTlsConfig::new().ca_certificate(Certificate::from_pem(read(ca)?)))
}

/// Peer port ki **mTLS** server config (PEM bytes se): apna cert/key, aur aane wale peer ka certificate `ca` se verify
/// hona zaroori (bina valid client cert ke handshake hi fail).
pub fn mtls_server_from_pem(cert: &[u8], key: &[u8], ca: &[u8]) -> ServerTlsConfig {
    ServerTlsConfig::new()
        .identity(Identity::from_pem(cert, key))
        .client_ca_root(Certificate::from_pem(ca))
}

/// Peer ki **mTLS** client config (PEM bytes se): doosre ka server certificate `ca` se verify, aur apna cert/key client
/// identity ki tarah dikhana (doosre node ka `client_ca_root` isi ko check karta hai).
pub fn mtls_client_from_pem(cert: &[u8], key: &[u8], ca: &[u8]) -> ClientTlsConfig {
    ClientTlsConfig::new()
        .ca_certificate(Certificate::from_pem(ca))
        .identity(Identity::from_pem(cert, key))
}

/// `mtls_server_from_pem`, par file paths se.
pub fn mtls_server_config(cert: &Path, key: &Path, ca: &Path) -> Result<ServerTlsConfig, String> {
    Ok(mtls_server_from_pem(&read(cert)?, &read(key)?, &read(ca)?))
}

/// `mtls_client_from_pem`, par file paths se.
pub fn mtls_client_config(cert: &Path, key: &Path, ca: &Path) -> Result<ClientTlsConfig, String> {
    Ok(mtls_client_from_pem(&read(cert)?, &read(key)?, &read(ca)?))
}
