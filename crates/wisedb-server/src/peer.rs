//! `WiseDbPeer` service: **alag peer port** par nodes ke beech Raft messages aur cluster admin (membership).
//! Client port (`WiseDb`) par ye RPC hain hi nahi: client token wala koi bhi Raft message ya membership badal nahi sakta.
//! Pehchaan: mTLS (peer certificate) ya (mTLS na ho to) shared token. Dekho `docs/decisions/0027-peer-port-membership.md`.

use std::collections::BTreeSet;
use std::sync::Arc;

use tonic::{Request, Response, Status};
use wisedb_raft::addr::peer_of;
use wisedb_raft::{ProposeError, RaftNode};

use crate::pb;
pub use crate::pb::wise_db_peer_server::{WiseDbPeer, WiseDbPeerServer};

/// Peer service: ek Raft node ka darwaza.
pub struct PeerService {
    node: Arc<RaftNode>,
}

impl PeerService {
    /// `node` ke liye peer service.
    pub fn new(node: Arc<RaftNode>) -> Self {
        Self { node }
    }

    // Fail-stop node ruka hua hai: peers ko jawab nahi deta (aadha jawab cluster ko bhrmit karega).
    fn check_alive(&self) -> Result<(), Status> {
        match self.node.fatal_error() {
            Some(why) => Err(Status::unavailable(format!(
                "node fail-stop mein hai: {why}"
            ))),
            None => Ok(()),
        }
    }
}

// Admin kaam ka nateeja `AdminResponse` mein: leader nahi to uska PEER address (admin peer port par hi hota hai).
fn admin_reply(r: Result<(), ProposeError>) -> pb::AdminResponse {
    match r {
        Ok(()) => pb::AdminResponse::default(),
        Err(ProposeError::NotLeader {
            leader_id,
            leader_addr,
        }) => pb::AdminResponse {
            error: format!("ye node leader nahi hai (leader: {leader_id:?})"),
            leader_addr: leader_addr
                .map(|a| peer_of(&a).to_string())
                .unwrap_or_default(),
            code: pb::ErrorCode::NotLeader as i32,
        },
        Err(e) => pb::AdminResponse {
            error: e.to_string(),
            leader_addr: String::new(),
            code: pb::ErrorCode::Unavailable as i32,
        },
    }
}

#[tonic::async_trait]
impl WiseDbPeer for PeerService {
    async fn raft(
        &self,
        request: Request<pb::RaftMessage>,
    ) -> Result<Response<pb::RaftMessage>, Status> {
        self.check_alive()?;
        let msg = request.into_inner();
        // Raft ka mana karna `error` field mein (transport error nahi): bhejne wala use `Unreachable` maanta hai.
        let reply = match self.node.handle_rpc(&msg.kind, &msg.payload).await {
            Ok(payload) => pb::RaftMessage {
                kind: String::new(),
                payload,
                error: String::new(),
            },
            Err(error) => pb::RaftMessage {
                kind: String::new(),
                payload: Vec::new(),
                error,
            },
        };
        Ok(Response::new(reply))
    }

    async fn add_learner(
        &self,
        request: Request<pb::AddLearnerRequest>,
    ) -> Result<Response<pb::AdminResponse>, Status> {
        self.check_alive()?;
        let r = request.into_inner();
        // Khaali address se node kabhi connect nahi ho paayega: shuru mein hi mana.
        if r.addr.is_empty() {
            return Err(Status::invalid_argument("addr khaali hai"));
        }
        Ok(Response::new(admin_reply(
            self.node.add_learner(r.id, r.addr).await,
        )))
    }

    async fn change_membership(
        &self,
        request: Request<pb::ChangeMembershipRequest>,
    ) -> Result<Response<pb::AdminResponse>, Status> {
        self.check_alive()?;
        let req = request.into_inner();
        let voters: BTreeSet<u64> = req.voters.into_iter().collect();
        if voters.is_empty() {
            return Err(Status::invalid_argument("voters list khaali hai"));
        }
        let r = if req.add_only {
            self.node.add_voters(voters).await
        } else {
            self.node.change_membership(voters).await
        };
        Ok(Response::new(admin_reply(r)))
    }

    async fn remove_node(
        &self,
        request: Request<pb::RemoveNodeRequest>,
    ) -> Result<Response<pb::AdminResponse>, Status> {
        self.check_alive()?;
        let id = request.into_inner().id;
        Ok(Response::new(admin_reply(self.node.remove_node(id).await)))
    }

    async fn cluster_status(
        &self,
        _request: Request<pb::ClusterStatusRequest>,
    ) -> Result<Response<pb::ClusterStatusResponse>, Status> {
        self.check_alive()?;
        let nodes = self
            .node
            .status()
            .into_iter()
            .map(|n| pb::NodeInfo {
                id: n.id,
                addr: n.addr,
                role: n.role,
                matched: n.matched,
                lag: n.lag,
                applied: n.applied,
            })
            .collect();
        Ok(Response::new(pb::ClusterStatusResponse { nodes }))
    }
}
