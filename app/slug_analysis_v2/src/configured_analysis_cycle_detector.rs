/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use dice::DynKey;
use dice::UserCycleDetector;
use dice::UserCycleDetectorGuard;
use dupe::Dupe;
use slug_loading_v2::bzl_load_cycle_detector;
use starlark_map::small_set::SmallSet;
use starlark_map::unordered_map::UnorderedMap;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::dice::ConfiguredConditionKey;
use crate::dice::ConfiguredNodeAnalysisKey;
use crate::dice::ConfiguredNodeAnalysisObservationKey;

pub fn analysis_cycle_detector() -> Arc<dyn UserCycleDetector> {
    Arc::new(CombinedCycleDetector {
        bzl: bzl_load_cycle_detector(),
        configured: Arc::new(ConfiguredAnalysisCycleDetector::new()),
    })
}

struct CombinedCycleDetector {
    bzl: Arc<dyn UserCycleDetector>,
    configured: Arc<ConfiguredAnalysisCycleDetector>,
}

impl UserCycleDetector for CombinedCycleDetector {
    fn start_computing_key(&self, key: &DynKey) -> Option<Arc<dyn UserCycleDetectorGuard>> {
        let bzl = self.bzl.start_computing_key(key);
        let configured = self.configured.start_computing_key(key);
        assert!(
            bzl.is_none() || configured.is_none(),
            "cycle detector key families must be disjoint"
        );
        bzl.or(configured)
    }

    fn finished_computing_key(&self, key: &DynKey) {
        self.bzl.finished_computing_key(key);
        self.configured.finished_computing_key(key);
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum CycleNode {
    Legacy(ConfiguredNodeAnalysisKey),
    Observed(ConfiguredNodeAnalysisKey),
    Condition(ConfiguredConditionKey),
}

impl fmt::Display for CycleNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Legacy(key) | Self::Observed(key) => write!(f, "{}", key.node()),
            Self::Condition(key) => write!(f, "condition {}", key.target()),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ConfiguredAnalysisCycle(Arc<[CycleNode]>);

impl fmt::Display for ConfiguredAnalysisCycle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("configured alias cycle")?;
        for node in self.0.iter() {
            write!(formatter, " -> {node}")?;
        }
        Ok(())
    }
}

pub(crate) struct ConfiguredAnalysisCycleGuard {
    key: Arc<CycleNode>,
    sender: mpsc::UnboundedSender<Event>,
    receiver: Mutex<Option<oneshot::Receiver<DetectedCycle>>>,
}

impl ConfiguredAnalysisCycleGuard {
    pub(crate) async fn guard_this<R, F>(&self, future: F) -> Result<R, ConfiguredAnalysisCycle>
    where
        F: Future<Output = R>,
    {
        let receiver = self
            .receiver
            .lock()
            .expect("configured cycle receiver lock poisoned")
            .take()
            .expect("configured alias guard is used once");
        tokio::pin!(receiver);
        tokio::select! {
            value = future => Ok(value),
            cycle = &mut receiver => Err(ConfiguredAnalysisCycle(
                cycle.map(|cycle| cycle.keys).unwrap_or_else(|_| Arc::from([])),
            )),
        }
    }
}

impl UserCycleDetectorGuard for ConfiguredAnalysisCycleGuard {
    fn add_edge(&self, key: &DynKey) {
        if let Some(child) = cycle_node(key) {
            let _ignored = self.sender.send(Event::Edge(self.key.dupe(), child));
        }
    }

    fn type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

struct ConfiguredAnalysisCycleDetector {
    sender: mpsc::UnboundedSender<Event>,
    _task: JoinHandle<()>,
}

impl ConfiguredAnalysisCycleDetector {
    fn new() -> Self {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut state = DetectorState::default();
            while let Some(event) = receiver.recv().await {
                state.handle(event);
                loop {
                    while let Ok(event) = receiver.try_recv() {
                        state.handle(event);
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(10)) => {
                            state.check();
                            break;
                        }
                        event = receiver.recv() => match event {
                            Some(event) => state.handle(event),
                            None => {
                                state.check();
                                return;
                            }
                        },
                    }
                }
            }
        });
        Self {
            sender,
            _task: task,
        }
    }

    fn start(&self, key: CycleNode) -> Arc<ConfiguredAnalysisCycleGuard> {
        let key = Arc::new(key);
        let (sender, receiver) = oneshot::channel();
        let _ignored = self.sender.send(Event::Started(key.dupe(), sender));
        Arc::new(ConfiguredAnalysisCycleGuard {
            key,
            sender: self.sender.clone(),
            receiver: Mutex::new(Some(receiver)),
        })
    }

    fn finish(&self, key: CycleNode) {
        let _ignored = self.sender.send(Event::Finished(key));
    }
}

impl UserCycleDetector for ConfiguredAnalysisCycleDetector {
    fn start_computing_key(&self, key: &DynKey) -> Option<Arc<dyn UserCycleDetectorGuard>> {
        cycle_node(key).map(|key| self.start(key) as Arc<dyn UserCycleDetectorGuard>)
    }

    fn finished_computing_key(&self, key: &DynKey) {
        if let Some(key) = cycle_node(key) {
            self.finish(key);
        }
    }
}

fn cycle_node(key: &DynKey) -> Option<CycleNode> {
    key.downcast_ref::<ConfiguredNodeAnalysisKey>()
        .cloned()
        .map(CycleNode::Legacy)
        .or_else(|| {
            key.downcast_ref::<ConfiguredNodeAnalysisObservationKey>()
                .map(|key| {
                    CycleNode::Observed(
                        ConfiguredNodeAnalysisKey::new(key.workspace().dupe(), key.node().clone())
                            .expect("observed configured key retains structural identity"),
                    )
                })
        })
        .or_else(|| {
            key.downcast_ref::<ConfiguredConditionKey>()
                .cloned()
                .map(CycleNode::Condition)
        })
}

enum Event {
    Started(Arc<CycleNode>, oneshot::Sender<DetectedCycle>),
    Finished(CycleNode),
    Edge(Arc<CycleNode>, CycleNode),
}

enum NodeState {
    Known,
    Cycle(DetectedCycle),
    Working {
        edges: SmallSet<u32>,
        sender: oneshot::Sender<DetectedCycle>,
    },
}

#[derive(Clone)]
struct DetectedCycle {
    keys: Arc<[CycleNode]>,
}

struct Node {
    key: Arc<CycleNode>,
    state: NodeState,
    incoming: u32,
}

enum Slot {
    Live(Node),
    Free(Option<u32>),
}

#[derive(Default)]
struct DetectorState {
    // This table only resolves identities. Edges and dirty roots retain their
    // insertion order for the cycle walk.
    ids: UnorderedMap<Arc<CycleNode>, u32>,
    nodes: Vec<Slot>,
    free: Option<u32>,
    dirty: SmallSet<u32>,
}

impl DetectorState {
    fn insert_node(&mut self, key: Arc<CycleNode>) -> u32 {
        let node = Slot::Live(Node {
            key: key.dupe(),
            state: NodeState::Known,
            incoming: 0,
        });
        let id = if let Some(id) = self.free {
            let Slot::Free(next) = std::mem::replace(&mut self.nodes[id as usize], node) else {
                unreachable!("free list points to a live configured node");
            };
            self.free = next;
            id
        } else {
            let id = u32::try_from(self.nodes.len()).expect("too many configured cycle nodes");
            self.nodes.push(node);
            id
        };
        self.ids.insert(key, id);
        id
    }

    fn node(&self, id: u32) -> &Node {
        match &self.nodes[id as usize] {
            Slot::Live(node) => node,
            Slot::Free(_) => unreachable!("live configured edge points to a free slot"),
        }
    }

    fn node_mut(&mut self, id: u32) -> &mut Node {
        match &mut self.nodes[id as usize] {
            Slot::Live(node) => node,
            Slot::Free(_) => unreachable!("live configured edge points to a free slot"),
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Started(key, sender) => {
                let id = self
                    .ids
                    .get(key.as_ref())
                    .copied()
                    .unwrap_or_else(|| self.insert_node(key));
                let node = self.node_mut(id);
                if let NodeState::Cycle(cycle) = &node.state {
                    let _ignored = sender.send(cycle.clone());
                } else {
                    let previous = std::mem::replace(
                        &mut node.state,
                        NodeState::Working {
                            edges: SmallSet::new(),
                            sender,
                        },
                    );
                    if let NodeState::Working { edges, .. } = previous {
                        self.detach_edges(edges);
                    }
                }
            }
            Event::Finished(key) => {
                if let Some(id) = self.ids.get(&key).copied() {
                    let previous =
                        std::mem::replace(&mut self.node_mut(id).state, NodeState::Known);
                    if let NodeState::Working { edges, .. } = previous {
                        self.detach_edges(edges);
                    }
                    // Incoming edges still belong to the active parents. They
                    // can already await a replacement of this computation.
                    self.retire_if_unreferenced(id);
                }
            }
            Event::Edge(from, to) => {
                let Some(from) = self
                    .ids
                    .get(from.as_ref())
                    .copied()
                    .filter(|&id| self.working(id))
                else {
                    return;
                };
                let to = self
                    .ids
                    .get(&to)
                    .copied()
                    .unwrap_or_else(|| self.insert_node(Arc::new(to)));
                let NodeState::Working { edges, .. } = &mut self.node_mut(from).state else {
                    unreachable!("edge source is working");
                };
                if edges.insert(to) {
                    let target = self.node_mut(to);
                    target.incoming = target
                        .incoming
                        .checked_add(1)
                        .expect("too many incoming edges");
                }
                self.dirty.insert(from);
            }
        }
    }

    fn detach_edges(&mut self, edges: SmallSet<u32>) {
        for child in edges {
            let node = self.node_mut(child);
            node.incoming = node
                .incoming
                .checked_sub(1)
                .expect("edge owns one incoming count");
            self.retire_if_unreferenced(child);
        }
    }

    fn retire_if_unreferenced(&mut self, id: u32) {
        let slot = &mut self.nodes[id as usize];
        if matches!(
            slot,
            Slot::Live(Node {
                state: NodeState::Known,
                incoming: 0,
                ..
            })
        ) {
            let Slot::Live(node) = std::mem::replace(slot, Slot::Free(self.free)) else {
                unreachable!("retiring a live configured slot");
            };
            self.ids.remove(node.key.as_ref());
            self.dirty.shift_remove(&id);
            self.free = Some(id);
        }
    }

    fn working(&self, id: u32) -> bool {
        matches!(
            self.nodes[id as usize],
            Slot::Live(Node {
                state: NodeState::Working { .. },
                ..
            })
        )
    }

    fn check(&mut self) {
        if self.ids.is_empty() {
            *self = Self::default();
            return;
        }
        let roots = std::mem::take(&mut self.dirty);
        let mut visited = SmallSet::new();
        for root in roots {
            let mut active = SmallSet::new();
            let mut stack = Vec::new();
            if self.working(root)
                && let Some(cycle) = self.find(root, &mut visited, &mut active, &mut stack)
            {
                self.notify(cycle);
            }
        }
    }

    fn find(
        &self,
        node: u32,
        visited: &mut SmallSet<u32>,
        active: &mut SmallSet<u32>,
        stack: &mut Vec<u32>,
    ) -> Option<Vec<u32>> {
        if !self.working(node) {
            return None;
        }
        if active.contains(&node) {
            return Some(stack[stack.iter().position(|id| *id == node).unwrap()..].to_vec());
        }
        if !visited.insert(node) {
            return None;
        }
        active.insert(node);
        stack.push(node);
        let NodeState::Working { edges, .. } = &self.node(node).state else {
            unreachable!("cycle walk visits a working node");
        };
        for &child in edges {
            if let Some(cycle) = self.find(child, visited, active, stack) {
                return Some(cycle);
            }
        }
        stack.pop();
        active.shift_remove(&node);
        None
    }

    fn notify(&mut self, ids: Vec<u32>) {
        let cycle = DetectedCycle {
            keys: ids
                .iter()
                .map(|id| self.node(*id).key.as_ref().clone())
                .collect(),
        };
        for id in ids {
            let state = std::mem::replace(
                &mut self.node_mut(id).state,
                NodeState::Cycle(cycle.clone()),
            );
            if let NodeState::Working { edges, sender } = state {
                self.detach_edges(edges);
                let _ignored = sender.send(cycle.clone());
            }
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use slug_identity_v2::CanonicalLabel;
    use slug_workspace_v2::NormalizedAbsolutePath;

    use super::*;
    use crate::key::ConfiguredNodeKey;

    fn node(name: &str) -> CycleNode {
        CycleNode::Legacy(
            ConfiguredNodeAnalysisKey::new(
                NormalizedAbsolutePath::new("/configured-cycle-test").unwrap(),
                ConfiguredNodeKey::null(CanonicalLabel::parse(&format!("@@//:{name}")).unwrap()),
            )
            .unwrap(),
        )
    }

    #[test]
    fn finishing_one_node_preserves_other_live_slots() {
        let mut state = DetectorState::default();
        let retired = node("retired");
        let parent = node("parent");
        let child = node("child");
        let (sender, _retired_receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(retired.clone()), sender));
        let (sender, _parent_receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(parent.clone()), sender));
        state.handle(Event::Edge(Arc::new(parent.clone()), child.clone()));
        state.handle(Event::Edge(Arc::new(parent.clone()), child.clone()));
        state.handle(Event::Edge(Arc::new(retired.clone()), retired.clone()));
        state.handle(Event::Edge(Arc::new(retired.clone()), child.clone()));
        let parent_id = state.ids[&parent];
        let child_id = state.ids[&child];
        let retired_id = state.ids[&retired];
        let queued = Arc::new(retired.clone());
        state.handle(Event::Finished(retired));
        assert_eq!(state.ids.get(&parent), Some(&parent_id));
        assert_eq!(state.ids.get(&child), Some(&child_id));
        assert_eq!(state.node(child_id).incoming, 1);
        assert!(!state.dirty.contains(&retired_id));

        let replacement = node("replacement");
        let (sender, _receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(replacement.clone()), sender));
        assert_eq!(state.ids[&replacement], retired_id);
        let ignored = node("ignored");
        state.handle(Event::Edge(queued, ignored.clone()));
        assert!(!state.ids.contains_key(&ignored));
        state.handle(Event::Finished(parent));
        assert_eq!(state.ids.len(), 1);
        state.handle(Event::Finished(replacement));
        assert!(state.ids.is_empty());
    }

    #[test]
    fn overlapping_completed_requests_do_not_retain_history() {
        let mut state = DetectorState::default();
        let anchor = node("anchor");
        let (sender, _anchor_receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(anchor.clone()), sender));
        for index in 0..1000 {
            let current = node(&format!("request{index}"));
            let missing = node(&format!("target{index}"));
            let (sender, _receiver) = oneshot::channel();
            state.handle(Event::Started(Arc::new(current.clone()), sender));
            state.handle(Event::Edge(Arc::new(current.clone()), missing));
            state.handle(Event::Finished(current));
            assert_eq!(state.nodes.len(), 3);
            assert_eq!(state.ids.len(), 1);
            assert!(state.dirty.len() <= 1);
        }
        state.handle(Event::Finished(anchor));
        assert!(state.ids.is_empty());
        assert!(state.dirty.is_empty());
        state.check();
        assert_eq!(state.nodes.capacity(), 0);
    }

    #[tokio::test]
    async fn pending_replacement_keeps_incoming_dependency_but_retires_old_outgoing_edges() {
        let mut state = DetectorState::default();
        let parent = node("parent");
        let target = node("target");
        let retired_dependency = node("retired_dependency");
        let (sender, mut parent_receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(parent.clone()), sender));
        let (sender, _old_receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(target.clone()), sender));
        state.handle(Event::Edge(Arc::new(parent.clone()), target.clone()));
        state.handle(Event::Edge(Arc::new(target.clone()), retired_dependency));
        state.handle(Event::Finished(target.clone()));
        assert_eq!(state.ids.len(), 2);
        state.check();
        assert!(matches!(
            parent_receiver.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        let (sender, replacement_receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(target.clone()), sender));
        state.handle(Event::Edge(Arc::new(target.clone()), parent.clone()));
        state.check();
        for receiver in [parent_receiver, replacement_receiver] {
            let cycle = receiver.await.unwrap();
            assert_eq!(cycle.keys.len(), 2);
            // The intervening check consumed the earlier roots. The replacement
            // supplies the next dirty root and anchors this cycle at target.
            assert_eq!(cycle.keys.as_ref(), &[target.clone(), parent.clone()]);
        }
        state.handle(Event::Finished(target));
        state.handle(Event::Finished(parent));
        assert!(state.ids.is_empty());
    }

    #[tokio::test]
    async fn compaction_preserves_live_cycles_and_replacement_is_not_poisoned() {
        let mut state = DetectorState::default();
        let a = node("a");
        let b = node("b");
        let removed = node("removed");
        let (sender, _receiver) = oneshot::channel();
        state.handle(Event::Started(Arc::new(removed.clone()), sender));
        let (sender, receiver_a) = oneshot::channel();
        state.handle(Event::Started(Arc::new(a.clone()), sender));
        state.handle(Event::Edge(Arc::new(a.clone()), b.clone()));
        let (sender, receiver_b) = oneshot::channel();
        state.handle(Event::Started(Arc::new(b.clone()), sender));
        state.handle(Event::Edge(Arc::new(b.clone()), a.clone()));
        state.handle(Event::Finished(removed));
        state.check();
        for receiver in [receiver_a, receiver_b] {
            let cycle = receiver.await.unwrap();
            assert_eq!(cycle.keys.len(), 2);
            assert!(cycle.keys.contains(&a) && cycle.keys.contains(&b));
        }
        state.handle(Event::Finished(a.clone()));
        state.handle(Event::Finished(b));
        assert!(state.ids.is_empty());
        let (sender, mut replacement) = oneshot::channel();
        state.handle(Event::Started(Arc::new(a.clone()), sender));
        state.check();
        assert!(matches!(
            replacement.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        state.handle(Event::Finished(a));
        assert!(state.ids.is_empty());
    }
}
