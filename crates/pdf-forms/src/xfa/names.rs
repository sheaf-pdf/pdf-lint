//! The names a packet gives, each kept once and known by a number.

use std::collections::HashMap;
use std::sync::Arc;

use pdf_objects::limits::{Budget, BudgetExhausted};

/// What a name costs to keep beside its bytes: its places in the list and in
/// the map, and its allocation's own.
const NAME: usize = 96;

/// Names by number, in the order they were met.
#[derive(Clone, Default)]
pub(super) struct Names {
    list: Vec<Arc<str>>,
    numbers: HashMap<Arc<str>, u32>,
}

impl Names {
    /// `name`'s number, a new one where it hasn't been met, charged to the
    /// budget's memory then.
    pub(super) fn number(
        &mut self,
        name: &str,
        budget: &mut Budget,
    ) -> Result<u32, BudgetExhausted> {
        if let Some(&number) = self.numbers.get(name) {
            return Ok(number);
        }
        budget.charge_memory(name.len() + NAME)?;
        // A packet read is under 4 GiB, so its names are fewer than 2^32.
        let number = self.list.len() as u32;
        let name: Arc<str> = name.into();
        self.list.push(Arc::clone(&name));
        self.numbers.insert(name, number);
        Ok(number)
    }

    /// Each name, in the order of their numbers.
    pub(super) fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        self.list.iter().map(|name| &**name)
    }

    /// The number of a name that was met.
    pub(super) fn find(&self, name: &str) -> Option<u32> {
        self.numbers.get(name).copied()
    }

    /// The name of a number given, to keep beside this.
    pub(super) fn shared(&self, number: u32) -> Arc<str> {
        (self.list.get(number as usize)).map_or_else(|| "".into(), Arc::clone)
    }

    /// The name of a number given.
    pub(super) fn name(&self, number: u32) -> &str {
        self.list.get(number as usize).map_or("", |name| name)
    }
}
