//! TLS (rustls, tonic ke zariye): server ek certificate + key dikhata hai, clients/peers ek CA se use verify karte hain.
//!
//! **Kyun:** token auth akela plaintext channel par token aur data sniff hone se nahi bachata. TLS channel encrypt karta hai
//! aur client ko pakka karta hai ki wo asli server se baat kar raha hai.
//! **Limit:** abhi mTLS nahi (server client certificate nahi maangta): client/peer ki pehchaan token se hoti hai.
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
