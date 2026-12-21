//! Node ka address string: Raft membership mein `BasicNode.addr` ek hi string hai, par ab har node ke do address hain
//! (peer port: Raft/admin; client port: `Execute`). Isliye string `peer#client` format mein hoti hai.
//! `#` na ho (purani/ek-address wali string, ya in-process tests) to dono hisse wahi poori string hain.

/// `peer` aur `client` address ko ek membership string mein jodo.
pub fn join_addr(peer: &str, client: &str) -> String {
    format!("{peer}#{client}")
}

/// Peer (Raft/admin) hissa: Raft transport isi par connect karta hai.
pub fn peer_of(addr: &str) -> &str {
    addr.split_once('#').map_or(addr, |(p, _)| p)
}

/// Client (`Execute`) hissa: leader redirect mein client ko yahi diya jaata hai.
pub fn client_of(addr: &str) -> &str {
    addr.split_once('#').map_or(addr, |(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_fallback() {
        let a = join_addr("https://h:1", "https://h:2");
        assert_eq!(peer_of(&a), "https://h:1");
        assert_eq!(client_of(&a), "https://h:2");
        // `#` nahi: dono wahi
        assert_eq!(peer_of("node1"), "node1");
        assert_eq!(client_of("node1"), "node1");
    }
}
