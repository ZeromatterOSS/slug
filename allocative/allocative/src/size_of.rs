/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::ptr;

use crate::Allocative;
use crate::Key;
use crate::Visitor;
use crate::visitor::NodeKind;
use crate::visitor::VisitorImpl;

/// Size of data allocated in unique pointers in the struct.
///
/// * Exclude self
/// * Exclude shared pointers
/// * For unique pointers, include the size of the pointee plus this function recursively
///
/// # Example
///
/// ```
/// use allocative::Allocative;
///
/// #[derive(Allocative)]
/// struct Foo {
///     data: Vec<u8>,
/// }
///
/// assert_eq!(
///     3,
///     allocative::size_of_unique_allocated_data(&Foo {
///         data: vec![10, 20, 30]
///     })
/// );
/// ```
pub fn size_of_unique_allocated_data(root: &dyn Allocative) -> usize {
    struct SizeOfUniqueAllocatedDataVisitor {
        /// Size we return.
        size: usize,
    }

    impl VisitorImpl for SizeOfUniqueAllocatedDataVisitor {
        fn enter_inline_impl(&mut self, _name: Key, size: usize, parent: NodeKind) {
            if let NodeKind::Unique = parent {
                self.size += size;
            }
        }

        fn enter_unique_impl(&mut self, _name: Key, _size: usize, _parent: NodeKind) {}

        fn enter_shared_impl(
            &mut self,
            _name: Key,
            _size: usize,
            _ptr: *const (),
            _parent: NodeKind,
        ) -> bool {
            false
        }

        fn exit_inline_impl(&mut self) {}

        fn exit_unique_impl(&mut self) {}

        fn exit_shared_impl(&mut self) {
            unreachable!("shared pointers are not visited")
        }

        fn exit_root_impl(&mut self) {}
    }

    let mut visitor_impl = SizeOfUniqueAllocatedDataVisitor { size: 0 };
    let mut visitor = Visitor {
        visitor: &mut visitor_impl,
        node_kind: NodeKind::Root,
    };
    root.visit(&mut visitor);
    visitor.exit();
    visitor_impl.size
}

/// Size of a piece of data and data allocated in unique pointers in the struct.
///
/// * Excludes shared pointers
///
/// # Example
///
/// ```
/// use allocative::Allocative;
///
/// #[derive(Allocative)]
/// struct Foo {
///     data: Vec<u8>,
/// }
///
/// assert_eq!(
///     3 + std::mem::size_of::<Vec<u8>>(),
///     allocative::size_of_unique(&Foo {
///         data: vec![10, 20, 30]
///     })
/// );
/// ```
pub fn size_of_unique<T>(root: &T) -> usize
where
    T: Allocative,
{
    std::mem::size_of::<T>() + size_of_unique_allocated_data(root)
}

/// Size of the storage described by `root`, counting each shared allocation
/// once by address. The caller owns the power-of-two scratch table, which is
/// cleared on entry. Returns `None` if any traversal or scratch limit is reached.
pub fn size_of_reachable_up_to(
    root: &dyn Allocative,
    byte_limit: usize,
    visit_limit: usize,
    addresses: &mut [*const ()],
) -> Option<usize> {
    const MAX_SHARED_DEPTH: usize = 64;
    const MAX_ADDRESS_PROBES: usize = 64;

    struct Meter<'a> {
        remaining: Option<usize>,
        visits: usize,
        shared_depth: usize,
        addresses: &'a mut [*const ()],
    }

    impl Meter<'_> {
        fn visit(&mut self, bytes: usize) -> bool {
            self.remaining = self.remaining.and_then(|remaining| {
                self.visits = self.visits.checked_sub(1)?;
                remaining.checked_sub(bytes)
            });
            self.remaining.is_some()
        }

        fn enter_address(&mut self, address: *const ()) -> Option<bool> {
            if address.is_null() {
                return None;
            }
            // Mix alignment and allocator size-class patterns before indexing.
            let bits = address.addr() as u64;
            let mixed = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            let mask = self.addresses.len() - 1;
            let mut index = (mixed ^ (mixed >> 31)) as usize & mask;
            for _ in 0..self.addresses.len().min(MAX_ADDRESS_PROBES) {
                let stored = &mut self.addresses[index];
                if stored.is_null() {
                    *stored = address;
                    return Some(true);
                }
                if *stored == address {
                    return Some(false);
                }
                index = (index + 1) & mask;
            }
            None
        }
    }

    impl VisitorImpl for Meter<'_> {
        fn should_continue(&self) -> bool {
            self.remaining.is_some()
        }

        fn enter_inline_impl(&mut self, _name: Key, size: usize, parent: NodeKind) {
            let bytes = if matches!(parent, NodeKind::Inline) {
                0
            } else {
                size
            };
            self.visit(bytes);
        }

        fn enter_unique_impl(&mut self, _name: Key, size: usize, _parent: NodeKind) {
            // A unique edge can itself describe allocated storage.
            self.visit(size);
        }

        fn enter_shared_impl(
            &mut self,
            _name: Key,
            size: usize,
            address: *const (),
            _parent: NodeKind,
        ) -> bool {
            if !self.visit(size) {
                return false;
            }
            match self.enter_address(address) {
                Some(true) if self.shared_depth < MAX_SHARED_DEPTH => {
                    self.shared_depth += 1;
                    true
                }
                Some(false) => false,
                _ => {
                    self.remaining = None;
                    false
                }
            }
        }

        fn exit_inline_impl(&mut self) {}
        fn exit_unique_impl(&mut self) {}
        fn exit_shared_impl(&mut self) {
            self.shared_depth -= 1;
        }
        fn exit_root_impl(&mut self) {}
    }

    if !addresses.len().is_power_of_two() {
        return None;
    }
    addresses.fill(ptr::null());
    let mut meter = Meter {
        remaining: Some(byte_limit),
        visits: visit_limit,
        shared_depth: 0,
        addresses,
    };
    let mut visitor = Visitor {
        visitor: &mut meter,
        node_kind: NodeKind::Root,
    };
    root.visit(&mut visitor);
    visitor.exit();
    meter.remaining.map(|remaining| byte_limit - remaining)
}

#[cfg(test)]
mod tests {
    use std::mem;
    use std::sync::Arc;

    use allocative_derive::Allocative;

    use crate as allocative;
    use crate::size_of_unique;
    use crate::size_of_unique_allocated_data;

    #[test]
    fn reachable_size_deduplicates_addresses_and_refuses_exhaustion() {
        const VISIT_LIMIT: usize = 4096;
        let payload = Arc::<[u8]>::from([17; 512]);
        let aliases = (Arc::clone(&payload), Arc::clone(&payload));
        let distinct = (payload, Arc::<[u8]>::from([17; 512]));
        let mut addresses = [std::ptr::null(); 2];
        let bytes =
            super::size_of_reachable_up_to(&aliases, 1023, VISIT_LIMIT, &mut addresses).unwrap();
        assert!(bytes >= 512);
        assert_eq!(
            super::size_of_reachable_up_to(&aliases, bytes, VISIT_LIMIT, &mut addresses),
            Some(bytes)
        );
        assert_eq!(
            super::size_of_reachable_up_to(&aliases, bytes - 1, VISIT_LIMIT, &mut addresses),
            None
        );
        assert_eq!(
            super::size_of_reachable_up_to(&distinct, 1023, VISIT_LIMIT, &mut addresses),
            None
        );
        assert!(
            super::size_of_reachable_up_to(&distinct, 2048, VISIT_LIMIT, &mut addresses).is_some()
        );
        assert_eq!(
            super::size_of_reachable_up_to(&distinct, 2048, VISIT_LIMIT, &mut addresses[..1]),
            None
        );
        assert_eq!(
            super::size_of_reachable_up_to(&aliases, 2048, 2, &mut addresses),
            None
        );
    }

    #[test]
    fn test_box() {
        #[derive(Allocative)]
        #[expect(dead_code)]
        struct Boxed {
            data: Box<u32>,
        }

        let boxed = Boxed { data: Box::new(17) };

        assert_eq!(mem::size_of::<u32>(), size_of_unique_allocated_data(&boxed));

        assert_eq!(
            mem::size_of::<u32>() + mem::size_of::<Boxed>(),
            size_of_unique(&boxed)
        );
    }

    #[test]
    fn test_box_slice() {
        #[derive(Allocative)]
        #[expect(dead_code)]
        struct Boxed {
            data: Box<[u32]>,
        }

        let boxed = Boxed {
            data: vec![1, 2, 3].into_boxed_slice(),
        };

        assert_eq!(
            mem::size_of::<u32>() * 3,
            size_of_unique_allocated_data(&boxed)
        );

        assert_eq!(
            mem::size_of::<Boxed>() + mem::size_of::<u32>() * 3,
            size_of_unique(&boxed)
        );
    }

    #[test]
    fn test_struct_in_box() {
        #[derive(Allocative)]
        #[expect(dead_code)]
        struct Data {
            a: u8,
            b: Box<u32>,
        }

        #[derive(Allocative)]
        #[expect(dead_code)]
        struct Boxed {
            data: Box<Data>,
        }

        let boxed = Boxed {
            data: Box::new(Data {
                a: 1,
                b: Box::new(2),
            }),
        };

        assert_eq!(
            mem::size_of::<Data>() + mem::size_of::<u32>(),
            size_of_unique_allocated_data(&boxed)
        );

        assert_eq!(
            mem::size_of::<Boxed>() + mem::size_of::<Data>() + mem::size_of::<u32>(),
            size_of_unique(&boxed)
        );
    }
}
