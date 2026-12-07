//! HomeSolar collector library: Modbus reading, simulation, sanity filtering, scheduling and
//! storage. The `collector` binary (`main.rs`) drives these in its poll loop.
pub mod fake;
pub mod modbus;
pub mod poller;
pub mod requests; // unit 12
pub mod sanity;
pub mod schedule;
pub mod simulator;
pub mod virtuals;
pub mod writer;
