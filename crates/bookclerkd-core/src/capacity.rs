//! Capacity shares: how a branch of several libraries splits its machine
//! between its own work and each library it joined.
//!
//! The machine's job slots come from this node's own heartbeat
//! ([`machine_slots`]): its CPU and memory budget (`node.runtime`) over
//! what one guest is assumed to need, and none while the operator drained
//! the node. The branch's own work comes first: every job its own workers
//! run takes a slot ([`CapacityShares::own_job`]). The slots left are
//! dealt out one at a time, in library id order, to each active link that
//! is still under its operator-set cap ([`split_slots`]), so links get
//! equal shares and a capped link's unused slots go to the others.
//!
//! Each link's client gets its share as a [`watch::Receiver`]: its claim
//! loop holds no more jobs than that (a smaller share cancels nothing, it
//! only stops claims until enough jobs finish), and its heartbeat reports
//! the library only that part of the machine's CPU and memory
//! ([`ShareSampler`]), so the library's scheduler never counts on the
//! whole machine.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bookclerk_control_plane::{
    BudgetShare, LinkJobCap, NodeHeartbeat, NodeSampler, NodeStatus, DEFAULT_GUEST_CPU_MILLICORES,
    DEFAULT_GUEST_MEMORY_BYTES,
};
use bookclerk_node_client::HeartbeatSource;
use tokio::sync::watch;

/// The most job slots a machine is counted as having, however large it
/// is; also the most jobs one link's client holds.
pub const MAX_MACHINE_SLOTS: usize = 16;

/// Slots the machine is counted as having before this node's first
/// heartbeat is recorded: none, so no library is handed work (or told of
/// capacity) before the operator's budget and drain setting are known.
pub const SLOTS_BEFORE_FIRST_HEARTBEAT: usize = 0;

/// The job slots this node's heartbeat says the machine has: its CPU
/// budget over [`DEFAULT_GUEST_CPU_MILLICORES`] and its memory budget over
/// [`DEFAULT_GUEST_MEMORY_BYTES`], whichever is smaller, from one to
/// [`MAX_MACHINE_SLOTS`]. A drained node (`schedulable = false`) has none,
/// so its libraries stop handing it work too.
#[must_use]
pub fn machine_slots(status: &NodeStatus) -> usize {
    if !status.schedulable {
        return 0;
    }
    let by_cpu = status.cpu_budget_millicores / DEFAULT_GUEST_CPU_MILLICORES;
    let slots = match status.memory_budget_bytes {
        Some(memory) => by_cpu.min(memory / DEFAULT_GUEST_MEMORY_BYTES),
        None => by_cpu,
    };
    usize::try_from(slots)
        .unwrap_or(0)
        .clamp(1, MAX_MACHINE_SLOTS)
}

/// Splits `machine` slots: `own_busy` go to the branch's own work first,
/// and the rest are dealt out one at a time, in the order of `caps`, to
/// each link still under its cap (`None` is uncapped).
///
/// # Returns
///
/// Each link's share, in the order of `caps`. The shares never add up to
/// more than `machine - own_busy`.
#[must_use]
pub fn split_slots(machine: usize, own_busy: usize, caps: &[Option<usize>]) -> Vec<usize> {
    let mut shares = vec![0; caps.len()];
    let mut left = machine.saturating_sub(own_busy);
    while left > 0 {
        let mut dealt = false;
        for (share, cap) in shares.iter_mut().zip(caps) {
            if left == 0 {
                break;
            }
            if cap.is_none_or(|cap| *share < cap) {
                *share += 1;
                left -= 1;
                dealt = true;
            }
        }
        if !dealt {
            break;
        }
    }
    shares
}

/// One link's entry in the share table.
struct LinkShare {
    /// The client run the entry belongs to; a later run of the same link
    /// replaces it, and only the owning run removes it.
    serial: u64,
    /// The operator's cap, in jobs.
    cap: Option<usize>,
    /// The link's share, as its client reads it.
    share: watch::Sender<usize>,
}

/// The share table's state.
struct State {
    /// Job slots the machine has.
    machine: usize,
    /// Jobs the branch's own workers run now.
    own_busy: usize,
    /// This node's own budget, from its last recorded heartbeat; `None`
    /// before the first.
    budget: Option<BudgetShare>,
    /// Each running link's entry, by parent library id.
    links: BTreeMap<String, LinkShare>,
    /// Caps saved while their link had no entry (a client starting
    /// between reading its link and registering); newer than what that
    /// client read, so registration takes them.
    pending_caps: BTreeMap<String, Option<usize>>,
}

impl State {
    /// Recomputes every link's share and tells the clients whose share
    /// changed.
    fn publish(&self) {
        let caps: Vec<Option<usize>> = self.links.values().map(|link| link.cap).collect();
        let shares = split_slots(self.machine, self.own_busy, &caps);
        for (link, share) in self.links.values().zip(shares) {
            link.share.send_if_modified(|current| {
                let changed = *current != share;
                *current = share;
                changed
            });
        }
    }
}

/// How this daemon splits the machine between its own work and each
/// library it is a branch of. One per daemon ([`crate::api::AppState::capacity`]).
pub struct CapacityShares {
    /// The table.
    state: Mutex<State>,
    /// Held by a cap change across its database write and
    /// [`CapacityShares::set_cap`], so changes apply in the order they were
    /// stored ([`CapacityShares::lock_cap_writes`]).
    cap_writes: tokio::sync::Mutex<()>,
}

/// Holds one slot for a job the branch's own workers run; dropping it
/// gives the slot back to the links.
pub struct OwnJob<'a> {
    /// The table the slot was taken from.
    shares: &'a CapacityShares,
}

impl Drop for OwnJob<'_> {
    fn drop(&mut self) {
        let mut state = self.shares.lock();
        state.own_busy = state.own_busy.saturating_sub(1);
        state.publish();
    }
}

/// A running link's entry in the share table, removed when this drops
/// (the client's task returned or was aborted), so the link's slots go to
/// the others.
pub struct ShareEntry {
    /// The table the entry is in.
    shares: Arc<CapacityShares>,
    /// The link.
    library_id: String,
    /// The client run that registered it.
    serial: u64,
}

impl ShareEntry {
    /// The entry registered in `shares` for run `serial` of the link to
    /// `library_id`.
    #[must_use]
    pub fn new(shares: Arc<CapacityShares>, library_id: &str, serial: u64) -> Self {
        Self {
            shares,
            library_id: library_id.to_owned(),
            serial,
        }
    }
}

impl Drop for ShareEntry {
    fn drop(&mut self) {
        self.shares.unregister(&self.library_id, self.serial);
    }
}

impl CapacityShares {
    /// An empty table with [`SLOTS_BEFORE_FIRST_HEARTBEAT`] slots.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                machine: SLOTS_BEFORE_FIRST_HEARTBEAT,
                own_busy: 0,
                budget: None,
                links: BTreeMap::new(),
                pending_caps: BTreeMap::new(),
            }),
            cap_writes: tokio::sync::Mutex::new(()),
        }
    }

    /// Locks the table, recovering from poisoning (every critical section
    /// leaves it consistent).
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Adds run `serial` of the link to `library_id` with its cap,
    /// replacing an earlier run's entry.
    ///
    /// # Returns
    ///
    /// The link's share, for its client's claim loop.
    pub fn register(
        &self,
        library_id: &str,
        serial: u64,
        cap: Option<LinkJobCap>,
    ) -> watch::Receiver<usize> {
        let (share, receiver) = watch::channel(0);
        let mut state = self.lock();
        // A cap saved since the caller read the link is the newer one.
        let cap = state
            .pending_caps
            .remove(library_id)
            .unwrap_or_else(|| cap.map(LinkJobCap::jobs));
        state
            .links
            .insert(library_id.to_owned(), LinkShare { serial, cap, share });
        state.publish();
        receiver
    }

    /// Removes run `serial` of the link to `library_id`; a later run's
    /// entry stays. Its slots go to the other links.
    pub fn unregister(&self, library_id: &str, serial: u64) {
        let mut state = self.lock();
        if state
            .links
            .get(library_id)
            .is_some_and(|link| link.serial == serial)
        {
            state.links.remove(library_id);
            state.publish();
        }
    }

    /// Serializes cap changes: hold the guard across storing a cap and
    /// [`CapacityShares::set_cap`], so two changes racing for one link
    /// leave the running link with the cap stored last.
    pub async fn lock_cap_writes(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.cap_writes.lock().await
    }

    /// Sets the cap of the link to `library_id`: at once when it runs, else
    /// when its client next registers.
    pub fn set_cap(&self, library_id: &str, cap: Option<LinkJobCap>) {
        let cap = cap.map(LinkJobCap::jobs);
        let mut state = self.lock();
        if let Some(link) = state.links.get_mut(library_id) {
            link.cap = cap;
            state.publish();
        } else {
            // A client may be starting with the cap it read before this
            // write; it takes this one when it registers.
            state.pending_caps.insert(library_id.to_owned(), cap);
        }
    }

    /// Sets the job slots the machine has (from [`machine_slots`]).
    pub fn set_machine(&self, slots: usize) {
        let mut state = self.lock();
        if state.machine != slots {
            state.machine = slots;
            state.publish();
        }
    }

    /// Records this node's heartbeat as stored: its job slots
    /// ([`machine_slots`]) and its budget, which each link's heartbeat
    /// gives its library a share of ([`ShareSampler`]).
    pub fn record_status(&self, status: &NodeStatus) {
        self.lock().budget = Some(BudgetShare {
            cpu_millicores: status.cpu_budget_millicores,
            memory_bytes: status.memory_budget_bytes,
        });
        self.set_machine(machine_slots(status));
    }

    /// This node's budget and job slots now: the budget is `None` before
    /// this node's first heartbeat is recorded.
    fn budget_and_machine(&self) -> (Option<BudgetShare>, usize) {
        let state = self.lock();
        (state.budget, state.machine)
    }

    /// Takes a slot for a job the branch's own workers run, until the
    /// returned guard drops.
    #[must_use]
    pub fn own_job(&self) -> OwnJob<'_> {
        let mut state = self.lock();
        state.own_busy = state.own_busy.saturating_add(1);
        state.publish();
        OwnJob { shares: self }
    }

    /// The share of the running link to `library_id`, in jobs; `None`
    /// while no client runs for it.
    #[must_use]
    pub fn share_of(&self, library_id: &str) -> Option<usize> {
        self.lock()
            .links
            .get(library_id)
            .map(|link| *link.share.borrow())
    }

    /// The job slots the machine has now.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn machine(&self) -> usize {
        self.lock().machine
    }
}

impl Default for CapacityShares {
    fn default() -> Self {
        Self::new()
    }
}

/// `value` scaled to `share` of `machine` slots, rounded down; zero when
/// the machine has no slots.
fn scaled(value: i64, share: usize, machine: usize) -> i64 {
    if machine == 0 {
        return 0;
    }
    let share = i128::try_from(share.min(machine)).unwrap_or(0);
    let machine = i128::try_from(machine).unwrap_or(1).max(1);
    i64::try_from(i128::from(value) * share / machine).unwrap_or(0)
}

/// A link's heartbeat source: this node's measurements, with CPU and memory
/// cut to the link's share of the machine ([`scale_heartbeat`]), so the
/// library sees only the part it may use. Free disk is the machine's (the libraries share the
/// files directory's filesystem, not slices of it).
pub struct ShareSampler {
    /// The node's own measurements.
    inner: NodeSampler,
    /// The link's share, in slots.
    share: watch::Receiver<usize>,
    /// The table the machine's slots are read from.
    shares: Arc<CapacityShares>,
    /// Reads this install's public origin now (`integrations.public_origin`),
    /// so the library labels it a remote branch, or a local one without.
    /// Called from the blocking sampling thread, never on the runtime.
    public_origin: PublicOriginSource,
}

/// Reads an install's current public origin; `None` when it has none.
pub type PublicOriginSource = Box<dyn Fn() -> Option<String> + Send>;

impl ShareSampler {
    /// A sampler for the link whose share `share` reports, stamping each
    /// sample with what `public_origin` reads.
    #[must_use]
    pub fn new(
        inner: NodeSampler,
        share: watch::Receiver<usize>,
        shares: Arc<CapacityShares>,
        public_origin: PublicOriginSource,
    ) -> Self {
        Self {
            inner,
            share,
            shares,
            public_origin,
        }
    }
}

/// `sample` as the library with `share` of `machine` slots sees it: that
/// fraction of the machine's CPU and memory, and of it only what the
/// machine has free now (a library is never told about headroom the rest
/// of the machine's work already took).
///
/// The totals stay physical: the library applies its own runtime budget
/// for this node on top (`record_node_heartbeat`), so cutting them to this
/// node's budget here would count the budget twice. This node's budget
/// still bounds the work: it sets the slots ([`machine_slots`]), the
/// claims stop at the share, and the heartbeat carries the share of this
/// node's budget ([`budget_share`]), which caps the library's.
#[must_use]
pub fn scale_heartbeat(sample: NodeHeartbeat, share: usize, machine: usize) -> NodeHeartbeat {
    let cpu = scaled(sample.cpu_millicores, share, machine);
    let memory = sample
        .memory_bytes
        .map(|value| scaled(value, share, machine));
    // Free CPU on the machine, capped at the share; the rest of the share
    // reads as used.
    let cpu_used = sample.cpu_used_millicores.map(|used| {
        let free = sample.cpu_millicores.saturating_sub(used).max(0);
        cpu.saturating_sub(free.min(cpu))
    });
    let memory_available = sample.memory_available_bytes.map(|available| {
        let available = available.max(0);
        match memory {
            Some(memory) => available.min(memory),
            None => scaled(available, share, machine),
        }
    });
    NodeHeartbeat {
        cpu_millicores: cpu,
        memory_bytes: memory,
        cpu_used_millicores: cpu_used,
        memory_available_bytes: memory_available,
        ..sample
    }
}

/// The part of this node's `budget` a link with `share` of `machine` slots
/// gives its library: that fraction of it, rounded down.
///
/// The library records the smaller of this and its own budget for the node
/// (`record_node_heartbeat`), so a library whose budget percentage is
/// higher than this node's own never plans more than this node budgeted.
#[must_use]
pub fn budget_share(budget: BudgetShare, share: usize, machine: usize) -> BudgetShare {
    BudgetShare {
        cpu_millicores: scaled(budget.cpu_millicores, share, machine),
        memory_bytes: budget
            .memory_bytes
            .map(|value| scaled(value, share, machine)),
    }
}

impl HeartbeatSource for ShareSampler {
    fn sample(&mut self) -> NodeHeartbeat {
        let mut sample = self.inner.sample();
        sample.public_origin = (self.public_origin)();
        let share = *self.share.borrow();
        let (budget, machine) = self.shares.budget_and_machine();
        let mut scaled_sample = scale_heartbeat(sample, share, machine);
        scaled_sample.budget_share = budget.map(|budget| budget_share(budget, share, machine));
        scaled_sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_highest_cap_is_the_most_a_link_can_hold() {
        assert_eq!(usize::from(LinkJobCap::MAX), MAX_MACHINE_SLOTS);
    }

    #[test]
    fn links_get_equal_shares_after_own_work() {
        assert_eq!(split_slots(4, 0, &[None, None]), vec![2, 2]);
        assert_eq!(split_slots(5, 0, &[None, None]), vec![3, 2]);
        assert_eq!(split_slots(4, 1, &[None, None]), vec![2, 1]);
        assert_eq!(split_slots(4, 4, &[None, None]), vec![0, 0]);
        assert_eq!(split_slots(2, 5, &[None]), vec![0]);
        assert_eq!(split_slots(0, 0, &[None, None]), vec![0, 0]);
        assert!(split_slots(3, 0, &[]).is_empty());
    }

    #[test]
    fn a_capped_links_unused_slots_go_to_the_others() {
        assert_eq!(split_slots(6, 0, &[Some(1), None, None]), vec![1, 3, 2]);
        assert_eq!(split_slots(6, 0, &[Some(0), None]), vec![0, 6]);
        assert_eq!(split_slots(6, 0, &[Some(1), Some(2)]), vec![1, 2]);
        assert_eq!(split_slots(3, 0, &[Some(5), None]), vec![2, 1]);
    }

    /// The shares never exceed what own work leaves, and a link never
    /// exceeds its cap, for every small machine.
    #[test]
    fn shares_respect_the_machine_and_every_cap() {
        let caps_list: [&[Option<usize>]; 4] = [
            &[None],
            &[Some(0), None, Some(2)],
            &[Some(1), Some(1)],
            &[None, None, None, Some(3)],
        ];
        for machine in 0..=MAX_MACHINE_SLOTS {
            for own in 0..=machine + 1 {
                for caps in caps_list {
                    let shares = split_slots(machine, own, caps);
                    let left = machine.saturating_sub(own);
                    let total: usize = shares.iter().sum();
                    assert!(total <= left);
                    for (share, cap) in shares.iter().zip(caps.iter()) {
                        assert!(cap.is_none_or(|cap| *share <= cap));
                    }
                    let room = caps.iter().any(Option::is_none)
                        || caps.iter().flatten().sum::<usize>() > total;
                    if room {
                        assert_eq!(total, left, "slots left idle: {machine} {own} {caps:?}");
                    }
                    let uncapped: Vec<_> = shares
                        .iter()
                        .zip(caps.iter())
                        .filter(|(_, cap)| cap.is_none())
                        .map(|(share, _)| *share)
                        .collect();
                    if let (Some(max), Some(min)) = (uncapped.iter().max(), uncapped.iter().min()) {
                        assert!(max - min <= 1, "unequal shares {shares:?}");
                    }
                }
            }
        }
    }

    fn status(cpu_budget: i64, memory_budget: Option<i64>, schedulable: bool) -> NodeStatus {
        NodeStatus {
            node_id: "n".into(),
            incarnation: String::new(),
            started_at: String::new(),
            heartbeat_at: String::new(),
            heartbeat_ms: 0,
            interval_ms: 15_000,
            cpu_millicores: cpu_budget,
            memory_bytes: memory_budget,
            cpu_budget_millicores: cpu_budget,
            memory_budget_bytes: memory_budget,
            schedulable,
            cpu_used_millicores: None,
            memory_available_bytes: None,
            files_dir_free_bytes: None,
            reserved: bookclerk_control_plane::GuestReservation::default(),
            running_guests: 0,
            availability_ppm: 0,
            online_since_ms: 0,
            cache_bytes: None,
            cache_budget_bytes: None,
            cache_swept_ms: None,
            public_origin: None,
            gpu_model: None,
            gpu_offered: false,
        }
    }

    #[test]
    fn the_machine_counts_what_its_budget_fits() {
        let gib = 1024 * 1024 * 1024;
        // Four cores at 80%: four guests by CPU, eight by memory.
        assert_eq!(machine_slots(&status(3_200, Some(4 * gib), true)), 4);
        // Memory is the tighter limit.
        assert_eq!(machine_slots(&status(6_400, Some(gib), true)), 2);
        // Memory unknown: CPU alone.
        assert_eq!(machine_slots(&status(1_600, None, true)), 2);
        // A tiny machine still runs one job.
        assert_eq!(machine_slots(&status(400, Some(gib), true)), 1);
        // A large one is capped.
        assert_eq!(
            machine_slots(&status(1_000_000, Some(1024 * gib), true)),
            MAX_MACHINE_SLOTS
        );
        // A drained node takes no work.
        assert_eq!(machine_slots(&status(3_200, Some(4 * gib), false)), 0);
    }

    #[test]
    fn a_link_hears_its_share_change() {
        let table = CapacityShares::new();
        table.set_machine(4);
        let a = table.register("a", 1, None);
        assert_eq!(*a.borrow(), 4);
        let b = table.register("b", 2, None);
        assert_eq!((*a.borrow(), *b.borrow()), (2, 2));
        {
            let _own = table.own_job();
            assert_eq!((*a.borrow(), *b.borrow()), (2, 1));
        }
        assert_eq!((*a.borrow(), *b.borrow()), (2, 2));
        table.set_cap("a", Some(LinkJobCap::new(1).unwrap()));
        assert_eq!((*a.borrow(), *b.borrow()), (1, 3));
        assert_eq!(table.share_of("a"), Some(1));
        assert_eq!(table.share_of("nope"), None);
        // A cap saved while a link is not registered yet is taken when it
        // registers, over the one its client read before.
        table.set_cap("c", Some(LinkJobCap::new(0).unwrap()));
        let c = table.register("c", 9, None);
        assert_eq!(*c.borrow(), 0);
        table.unregister("c", 9);
        // A stale run's removal leaves the current entry.
        let b2 = table.register("b", 3, None);
        table.unregister("b", 2);
        assert_eq!(*b2.borrow(), 3);
        table.unregister("b", 3);
        assert_eq!(*a.borrow(), 1);
        table.set_cap("a", None);
        // Its slots went back once it left.
        assert_eq!(*a.borrow(), 4);
        table.set_machine(0);
        assert_eq!(*a.borrow(), 0);
    }

    #[test]
    fn a_library_hears_only_its_share_of_the_machine() {
        let sample = NodeHeartbeat {
            incarnation: "i".into(),
            started_at: "s".into(),
            interval: Duration::from_secs(15),
            cpu_millicores: 8_000,
            memory_bytes: Some(16_000),
            cpu_used_millicores: Some(1_000),
            memory_available_bytes: Some(12_000),
            files_dir_free_bytes: Some(5),
            cache: None,
            public_origin: None,
            budget_share: None,
            gpu_model: None,
        };
        // Half the machine; the machine is mostly idle, so the library's
        // half is all free.
        let half = scale_heartbeat(sample.clone(), 2, 4);
        assert_eq!(half.cpu_millicores, 4_000);
        assert_eq!(half.memory_bytes, Some(8_000));
        assert_eq!(half.cpu_used_millicores, Some(0));
        assert_eq!(half.memory_available_bytes, Some(8_000));
        assert_eq!(half.files_dir_free_bytes, Some(5));
        // A busy machine leaves less than the share free.
        let busy = NodeHeartbeat {
            cpu_used_millicores: Some(6_000),
            memory_available_bytes: Some(3_000),
            ..sample.clone()
        };
        let quarter = scale_heartbeat(busy, 1, 4);
        assert_eq!(quarter.cpu_millicores, 2_000);
        assert_eq!(quarter.cpu_used_millicores, Some(0));
        assert_eq!(quarter.memory_available_bytes, Some(3_000));
        let busier = NodeHeartbeat {
            cpu_used_millicores: Some(7_500),
            memory_available_bytes: Some(1_000),
            ..sample.clone()
        };
        let quarter = scale_heartbeat(busier, 1, 4);
        assert_eq!(quarter.cpu_used_millicores, Some(1_500));
        assert_eq!(quarter.memory_available_bytes, Some(1_000));
        let none = scale_heartbeat(sample.clone(), 0, 4);
        assert_eq!(none.cpu_millicores, 0);
        assert_eq!(none.memory_bytes, Some(0));
        assert_eq!(none.cpu_used_millicores, Some(0));
        assert_eq!(none.memory_available_bytes, Some(0));
        assert_eq!(scale_heartbeat(sample.clone(), 3, 0).cpu_millicores, 0);
        assert_eq!(scale_heartbeat(sample, 9, 4).cpu_millicores, 8_000);
    }

    /// No slots before the first recorded heartbeat, then the slots its
    /// budget fits; none while drained.
    #[test]
    fn recording_a_status_sets_the_slots() {
        let table = CapacityShares::new();
        // Until then a link gets no share and reports no capacity, however
        // small the budget turns out to be or if the node is drained.
        let share = table.register("c1", 1, None);
        assert_eq!(table.machine(), 0);
        assert_eq!(*share.borrow(), 0);
        let sample = NodeHeartbeat {
            incarnation: "i".into(),
            started_at: "s".into(),
            interval: Duration::from_secs(15),
            cpu_millicores: 2_000,
            memory_bytes: Some(16_000),
            cpu_used_millicores: Some(0),
            memory_available_bytes: Some(16_000),
            files_dir_free_bytes: None,
            cache: None,
            public_origin: None,
            budget_share: None,
            gpu_model: None,
        };
        let early = scale_heartbeat(sample, *share.borrow(), table.machine());
        assert_eq!(early.cpu_millicores, 0);
        assert_eq!(early.memory_bytes, Some(0));
        // A drained node stays at no slots once recorded.
        let gib = 1024 * 1024 * 1024;
        table.record_status(&status(3_200, Some(4 * gib), false));
        assert_eq!(table.machine(), 0);
        assert_eq!(*share.borrow(), 0);
        let recorded = status(3_200, Some(4 * gib), true);
        table.record_status(&recorded);
        assert_eq!(table.machine(), 4);
        assert_eq!(*share.borrow(), 4);
    }

    /// Each sample carries the install's public origin as read at that
    /// moment, so a change reaches the library on the next heartbeat.
    #[test]
    fn samples_carry_the_public_origin_read_now() {
        let files = tempfile::tempdir().expect("tempdir");
        let table = Arc::new(CapacityShares::new());
        let share = table.register("c1", 1, None);
        let origin = Arc::new(std::sync::Mutex::new(None::<String>));
        let read = Arc::clone(&origin);
        let mut sampler = ShareSampler::new(
            NodeSampler::new(files.path()),
            share,
            Arc::clone(&table),
            Box::new(move || read.lock().map(|o| o.clone()).unwrap_or(None)),
        );
        assert_eq!(sampler.sample().public_origin, None);
        *origin.lock().expect("lock") = Some("https://branch.example".into());
        assert_eq!(
            sampler.sample().public_origin.as_deref(),
            Some("https://branch.example")
        );
    }

    /// Each link's heartbeat gives its library its share of this node's
    /// own budget, so a library with a higher budget percentage cannot
    /// plan more than this node budgeted (8,000 mc at a 40% budget is
    /// 3,200 mc, however much a library's 80% would allow).
    #[test]
    fn each_link_carries_its_share_of_the_branch_budget() {
        let files = tempfile::tempdir().expect("files");
        let table = Arc::new(CapacityShares::new());
        let first = table.register("c1", 1, None);
        let second = table.register("c2", 2, None);
        let mut sampler = ShareSampler::new(
            NodeSampler::new(files.path()),
            first,
            Arc::clone(&table),
            Box::new(|| None),
        );
        assert_eq!(
            sampler.sample().budget_share,
            None,
            "no budget before the first beat"
        );
        let mut status = status(3_200, Some(8 << 30), true);
        status.cpu_millicores = 8_000;
        table.record_status(&status);
        let machine = machine_slots(&status);
        let shares = (*sampler.share.borrow(), *second.borrow());
        assert_eq!(shares.0 + shares.1, machine);
        let sampled = sampler.sample().budget_share.expect("a budget share");
        let budget = BudgetShare {
            cpu_millicores: 3_200,
            memory_bytes: Some(8 << 30),
        };
        assert_eq!(sampled, budget_share(budget, shares.0, machine));
        let other = budget_share(budget, shares.1, machine);
        assert!(sampled.cpu_millicores + other.cpu_millicores <= 3_200);
        assert_eq!(budget_share(budget, machine, machine), budget);
        assert_eq!(budget_share(budget, 1, 0).cpu_millicores, 0);
    }
}
