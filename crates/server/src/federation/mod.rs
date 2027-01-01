//! Federation: this server as other servers see it, their requests and
//! cards, relaying, replicas, moves, failovers, networks and the copies and
//! set-aside state that moving a conversation needs.

pub mod aside;
pub mod collecting;
pub mod failover;
pub mod moves;
pub mod network;
pub mod peer;
pub mod relay;
pub mod replicas;
pub mod servers;
