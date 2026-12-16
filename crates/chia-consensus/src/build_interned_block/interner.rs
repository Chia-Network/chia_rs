use clvmr::allocator::{Allocator, NodePtr, SExp};
use std::collections::HashMap;

/// One entry added to an `Interner` table, recorded so a rejected batch can be
/// rolled back.
enum Added {
    Node(NodePtr),
    Atom(NodePtr),
    Pair((u32, u32)),
}

/// A hash-cons table over the builder's allocator, kept across batches. Each
/// distinct atom (by content) and pair (by canonical children) gets a
/// canonical id. `vbytes` is the interned vbyte weight of everything added so
/// far: `atom_bytes + 2*atoms + 3*pairs`, the same weight `interned_vbytes`
/// computes. Since that weight is a plain sum over unique nodes, the marginal
/// vbytes of a new root is exactly the weight of its new nodes.
#[derive(Default)]
pub(super) struct Interner {
    canon: HashMap<NodePtr, u32>,
    atoms: HashMap<Vec<u8>, u32>,
    pairs: HashMap<(u32, u32), u32>,
    vbytes: u64,
    journal: Vec<Added>,
}

impl Interner {
    pub(super) fn vbytes(&self) -> u64 {
        self.vbytes
    }

    fn new_id(&self) -> u32 {
        (self.atoms.len() + self.pairs.len()) as u32
    }

    /// Add every node reachable from `root` to the table. The walk stops at
    /// nodes already in `canon`, so the work is proportional to the nodes
    /// created since the last call.
    pub(super) fn add(&mut self, a: &Allocator, root: NodePtr) {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if self.canon.contains_key(&node) {
                continue;
            }
            let id = match a.sexp(node) {
                SExp::Atom => {
                    let atom = a.atom(node);
                    let buf: &[u8] = atom.as_ref();
                    if let Some(id) = self.atoms.get(buf) {
                        *id
                    } else {
                        let id = self.new_id();
                        self.vbytes += buf.len() as u64 + 2;
                        self.atoms.insert(buf.to_vec(), id);
                        self.journal.push(Added::Atom(node));
                        id
                    }
                }
                SExp::Pair(left, right) => {
                    let (Some(&l), Some(&r)) = (self.canon.get(&left), self.canon.get(&right))
                    else {
                        stack.push(node);
                        stack.push(right);
                        stack.push(left);
                        continue;
                    };
                    if let Some(id) = self.pairs.get(&(l, r)) {
                        *id
                    } else {
                        let id = self.new_id();
                        self.vbytes += 3;
                        self.pairs.insert((l, r), id);
                        self.journal.push(Added::Pair((l, r)));
                        id
                    }
                }
            };
            self.canon.insert(node, id);
            self.journal.push(Added::Node(node));
        }
    }

    /// Keep everything added since the last commit or rollback.
    pub(super) fn commit(&mut self) {
        self.journal.clear();
    }

    /// Remove everything added since the last commit, restoring `vbytes`. Must
    /// be called while the added nodes are still live in `a`.
    pub(super) fn rollback(&mut self, a: &Allocator) {
        for entry in self.journal.drain(..) {
            match entry {
                Added::Node(node) => {
                    self.canon.remove(&node);
                }
                Added::Atom(node) => {
                    let atom = a.atom(node);
                    let buf: &[u8] = atom.as_ref();
                    self.vbytes -= buf.len() as u64 + 2;
                    self.atoms.remove(buf);
                }
                Added::Pair(key) => {
                    self.vbytes -= 3;
                    self.pairs.remove(&key);
                }
            }
        }
    }
}
