//! Naya node cluster mein shamil hota hai (`--join <leader-peer-addr>`): leader use **learner** banata hai (catch-up tak
//! intezaar), phir voters ki list mein jodta hai. Leader nahi mila to wo bataya hua leader par dobara.

use std::time::{Duration, Instant};

use tonic::Request;

use crate::pb::{AddLearnerRequest, ChangeMembershipRequest, ErrorCode};
use crate::transport::GrpcTransport;

/// Bina kisi pragati ke join ki koshish itni der (leader election samet). Snapshot aata rahe to ghadi har baar naye sire
/// se: bada database lene mein isse kahin zyada lag sakta hai.
const JOIN_DEADLINE: Duration = Duration::from_secs(300);

/// `me` = is node ka poora address (`peer#client`). `start` ek peer address hai (koi bhi node; follower ho to leader
/// ka pata dekar redirect karta hai).
pub async fn join_cluster(
    transport: &GrpcTransport,
    start: &str,
    id: u64,
    me: &str,
) -> Result<(), String> {
    join_cluster_watching(transport, start, id, me, || 0).await
}

/// `join_cluster`, jahan `progress` batata hai ki ab tak kitna snapshot aa chuka (koi bhi badhta number).
pub async fn join_cluster_watching(
    transport: &GrpcTransport,
    start: &str,
    id: u64,
    me: &str,
    progress: impl Fn() -> u64,
) -> Result<(), String> {
    let mut end = Instant::now() + JOIN_DEADLINE;
    let mut seen = progress();
    let mut target = start.to_string();
    loop {
        let now = progress();
        if now != seen {
            seen = now;
            end = Instant::now() + JOIN_DEADLINE;
        }
        if Instant::now() >= end {
            return Err("join ka waqt nikal gaya".into());
        }
        match try_join(transport, &target, id, me).await {
            Ok(()) => return Ok(()),
            // Leader nahi: usi ke peer address par.
            Err(Retry::Redirect(leader)) => target = leader,
            // Abhi nahi ho sakta (election chal rahi, peer abhi uth raha): thodi der baad.
            Err(Retry::Later(why)) => {
                eprintln!("join: {why}; dobara koshish");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(Retry::Fatal(why)) => return Err(why),
        }
    }
}

enum Retry {
    Redirect(String),
    Later(String),
    Fatal(String),
}

async fn try_join(t: &GrpcTransport, addr: &str, id: u64, me: &str) -> Result<(), Retry> {
    let mut c = t.peer_client(addr).map_err(Retry::Fatal)?;
    // 1. Learner jodo (blocking: catch-up tak).
    let mut req = Request::new(AddLearnerRequest {
        id,
        addr: me.to_string(),
    });
    t.attach(&mut req).map_err(Retry::Fatal)?;
    let r = c
        .add_learner(req)
        .await
        .map_err(|e| Retry::Later(format!("{addr}: {}", e.message())))?
        .into_inner();
    check(r)?;
    // 2. Catch-up ho chuka: ab voter banao.
    // Incremental `add_only`: sirf apne ko voters mein jodo (poori list bhejne se dusra ek-saath badlaav mit sakta tha).
    let mut req = Request::new(ChangeMembershipRequest {
        voters: vec![id],
        add_only: true,
    });
    t.attach(&mut req).map_err(Retry::Fatal)?;
    let r = c
        .change_membership(req)
        .await
        .map_err(|e| Retry::Later(e.message().to_string()))?
        .into_inner();
    check(r)
}

// AdminResponse -> Ok / redirect / baad mein / pakka error.
fn check(r: crate::pb::AdminResponse) -> Result<(), Retry> {
    if r.error.is_empty() {
        return Ok(());
    }
    match ErrorCode::try_from(r.code) {
        Ok(ErrorCode::NotLeader) if !r.leader_addr.is_empty() => {
            Err(Retry::Redirect(r.leader_addr))
        }
        Ok(ErrorCode::NotLeader | ErrorCode::Unavailable) => Err(Retry::Later(r.error)),
        _ => Err(Retry::Fatal(r.error)),
    }
}
