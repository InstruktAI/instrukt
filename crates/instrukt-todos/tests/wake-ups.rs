//! The runner's wake-up over the real work record, in the test's own process:
//! which conversation it wakes or starts, and what it leaves alone. What needs
//! the command, a restart or a real runtime is in the CLI crate's files named
//! after the same features.
#![cfg(test)]

#[path = "wake-ups/computer.rs"]
mod computer;
#[path = "wake-ups/delivery_cycle.rs"]
mod delivery_cycle;
#[path = "wake-ups/task_timing.rs"]
mod task_timing;
#[path = "wake-ups/work_dispatch.rs"]
mod work_dispatch;
