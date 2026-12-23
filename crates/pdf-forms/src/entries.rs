//! What of a form is read only when it's asked for: the order its fields are
//! calculated in, and, by a field's index, its alternate name, its additional actions and
//! the scripts among them.

use std::collections::HashMap;

use pdf_objects::fault::{Sink, map_sink};
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, ObjectId, Resolve, Value, access};
use pdf_semantics::action::{self, AdditionalActions};
use pdf_semantics::script::{self, Script, Trigger};

use crate::error::Error;
use crate::fault::Fault;
use crate::form::Form;
use crate::read::Reader;

/// Entries [`read`](Self::read) leaves alone, which a caller that reads a
/// form for its names and values pays nothing for.
impl<'o> Form<'o> {
    /// The fields the form's `/CO` lists, in its order: those whose value a
    /// script calculates, in the order they're calculated anew once another
    /// field's value changes (ISO 32000-2, §12.7.3, Table 224). Each is its
    /// index in [`fields`](Self::fields), a field listed twice given twice.
    /// Nothing says whether it has such a script.
    ///
    /// An element names a field by its object, or by one of its widgets',
    /// under PDFium's rules through one reference. One that names none, a
    /// dictionary written in place among them, is left out and told as
    /// [`Fault::CalculationNoField`]. A field that only a page's widget makes
    /// is one of the form's where it was read with its pages
    /// ([`read_on`](Self::read_on)) under PDFium's rules. `rules` are those
    /// the form was read under.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Budget`] where the array's elements, a unit of work
    /// each, or what's kept of them are past what's left of `budget`, or
    /// [`Error::Unreadable`] on locked, I/O, or reader-cap failures.
    pub fn calculation_order<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Vec<usize>, Error> {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        let Some(dict) = self.dict() else {
            return Ok(Vec::new());
        };
        let Some((items, within)) = reader.array_entry(dict, self.id(), "CO")? else {
            return Ok(Vec::new());
        };
        let kept = size_of::<Option<ObjectId>>()
            + size_of::<(ObjectId, Option<usize>)>()
            + size_of::<usize>();
        reader.budget.charge_work(items.len() as u64)?;
        (reader.budget).charge_memory(items.len().saturating_mul(kept))?;

        // What each element names, then the field each of those is, in one
        // pass over the form's.
        let mut listed = Vec::with_capacity(items.len());
        let mut named: HashMap<ObjectId, Option<usize>> = HashMap::new();
        for item in items {
            let id = (reader.dict_element(item, within)?).and_then(|(_, id)| id);
            named.extend(id.map(|id| (id, None)));
            listed.push(id);
        }
        for (index, field) in self.fields().iter().enumerate() {
            let widgets = field.widgets().iter().map(|widget| widget.id());
            for id in widgets.chain([field.id()]).flatten() {
                if let Some(found) = named.get_mut(&id) {
                    found.get_or_insert(index);
                }
            }
        }

        let mut order = Vec::with_capacity(items.len());
        for (item, id) in items.iter().zip(listed) {
            match id.and_then(|id| named.get(&id).copied().flatten()) {
                Some(index) => order.push(index),
                None => reader.say(within, item.at(), Fault::CalculationNoField),
            }
        }
        Ok(order)
    }

    /// The alternate name (`/TU`) of the field at `index` in
    /// [`fields`](Self::fields), which names it to a person in place of its
    /// partial name, in a message or to a screen reader (ISO 32000-2,
    /// §12.7.4.1, Table 226). None where it has none, or no field is there.
    ///
    /// Under [`Rules::Iso`] it's the field's own. Under [`Rules::Pdfium`] a
    /// field with none takes its nearest ancestor's, as PDFium's
    /// `GetAlternateName` does (as of chromium/8152), and one that holds an
    /// entry of no text, `null` among it, has none; but the text of a stream,
    /// which PDFium reads, is none here and told. `rules` are those the form
    /// was read under.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Budget`] where the fields gone through, a unit of
    /// work each, or the name's text are past what's left of `budget`, or
    /// [`Error::Unreadable`] on locked, I/O, or reader-cap failures.
    pub fn alternate_name<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        index: usize,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<String>, Error> {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        if rules == Rules::Iso {
            let Some(field) = self.fields().get(index) else {
                return Ok(None);
            };
            reader.budget.charge_work(1)?;
            return reader.text_entry(field.dict(), field.id(), "TU");
        }
        let Some((_, held)) = self.held_up(&mut reader, index, "TU")? else {
            return Ok(None);
        };
        // `GetUnicodeText` follows no reference that's held.
        if held.object.as_reference().is_some() {
            reader.say(held.owner, held.object.at(), Fault::WrongType { key: "TU" });
            return Ok(None);
        }
        match reader.name_of(held, "TU")? {
            Some(bytes) => Ok(Some(reader.decoded(bytes)?)),
            None => Ok(None),
        }
    }

    /// The additional actions (`/AA`) of the field at `index` in
    /// [`fields`](Self::fields): what a keystroke in it, its value being
    /// formatted, validated or calculated runs, and what a widget's events
    /// do where the field is its own widget (ISO 32000-2, §12.6.3, Tables 197
    /// and 199). None where it has none, or no field is there.
    ///
    /// Under [`Rules::Iso`] they're the field's own. Under
    /// [`Rules::Pdfium`] a field with none takes its nearest ancestor's, as
    /// PDFium's `GetAdditionalAction` does (as of chromium/8152), and one
    /// whose entry is no dictionary, `null` among it, has none. `rules` are
    /// those the form was read under.
    ///
    /// They're the field's alone. A widget that isn't its field's own
    /// dictionary may hold some too, which [`Widget::annot`] reads, and which
    /// PDFium goes by where the field has none for the event.
    ///
    /// [`Widget::annot`]: crate::Widget::annot
    ///
    /// # Errors
    ///
    /// Returns [`Error::Budget`] where the fields gone through, a unit of
    /// work each, or what's kept are past what's left of `budget`,
    /// [`Error::Limit`] where an action's `/Next` chain is past
    /// [`ACTION_CHAIN`](pdf_semantics::ACTION_CHAIN), or
    /// [`Error::Unreadable`] on locked, I/O, or reader-cap failures.
    pub fn additional_actions<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        index: usize,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<AdditionalActions>, Error> {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        let Some((dict, id)) = self.acts_by(&mut reader, index, true)? else {
            return Ok(None);
        };
        let objects: &dyn Resolve<'o> = &reader.objects;
        let mut sink = map_sink(&mut *reader.sink, |at, fault| Some((at, of_action(fault))));
        let read = action::read_additional(objects, dict, id, rules, &mut sink);
        let actions = read.map_err(pdf_annots::Error::from)?;
        if actions.is_some() {
            (reader.budget).charge_memory(size_of::<AdditionalActions>())?;
        }
        Ok(actions)
    }

    /// The scripts `trigger` runs of the field at `index` in
    /// [`fields`](Self::fields), in the order they're run in: those of each
    /// JavaScript action of the chain its `/AA` holds for it, or its `/A` for
    /// [`Trigger::Activate`]. None where there's no such chain, no script in
    /// it, or no field there. Nothing is decoded: [`Script::text`] gives a
    /// script's text, which is the file's and untrusted, and nothing here
    /// runs it.
    ///
    /// The scripts of a keystroke, a format, a validation and a calculation
    /// are the field's, of the `/AA`
    /// [`additional_actions`](Self::additional_actions) reads, an ancestor's
    /// among them under [`Rules::Pdfium`]. Any other trigger is a widget's
    /// event, and its scripts those the field's own dictionary holds, where
    /// it's its own widget. A widget that isn't may have scripts for each
    /// trigger too: [`script::triggered`] gives them of its dictionary
    /// ([`Widget::dict`]). `rules` are those the form was read under.
    ///
    /// [`Widget::dict`]: crate::Widget::dict
    ///
    /// # Errors
    ///
    /// As [`additional_actions`](Self::additional_actions) fails.
    pub fn scripts<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        index: usize,
        trigger: Trigger,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Vec<Script<'o>>, Error> {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        let of_field = matches!(
            trigger,
            Trigger::Keystroke | Trigger::Format | Trigger::Validate | Trigger::Calculate
        );
        let Some((dict, id)) = self.acts_by(&mut reader, index, of_field)? else {
            return Ok(Vec::new());
        };
        let objects: &dyn Resolve<'o> = &reader.objects;
        let mut sink = map_sink(&mut *reader.sink, |at, fault| Some((at, of_action(fault))));
        let read = script::triggered(objects, dict, id, trigger, rules, &mut sink);
        let scripts = read.map_err(pdf_annots::Error::from)?;
        (reader.budget).charge_memory(scripts.len().saturating_mul(size_of::<Script<'_>>()))?;
        Ok(scripts)
    }

    /// The dictionary whose `/AA` the field at `index` goes by, with its
    /// number: the field's own, or, where they're `inherited`, that of the
    /// field that holds the attribute under [`Rules::Pdfium`], none where
    /// what's held is no dictionary, told.
    fn acts_by<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        reader: &mut Reader<'_, R, S>,
        index: usize,
        inherited: bool,
    ) -> Result<Option<(&'o Dict, Option<ObjectId>)>, Error> {
        let index = if inherited && reader.rules != Rules::Iso {
            let Some((index, held)) = self.held_up(reader, index, "AA")? else {
                return Ok(None);
            };
            // `ToDictionary`: a stream is none, nor a reference held.
            if !matches!(held.object.value(), Value::Dict(_)) {
                let wrong = Fault::WrongType { key: "AA" };
                reader.say(held.owner, held.object.at(), wrong);
                return Ok(None);
            }
            index
        } else {
            reader.budget.charge_work(1)?;
            index
        };
        let field = self.fields().get(index);
        Ok(field.map(|field| (field.dict(), field.id())))
    }

    /// The attribute `key` of the field at `index`, its own or its nearest
    /// ancestor's, held as the rules hold one
    /// ([`Reader::attribute`]), with the index of the field that holds it; a
    /// unit of work each field gone through.
    fn held_up<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        reader: &mut Reader<'_, R, S>,
        index: usize,
        key: &'static str,
    ) -> Result<Option<(usize, access::Reached<'o>)>, Error> {
        let mut at = Some(index);
        while let Some((index, field)) = at.and_then(|at| Some((at, self.fields().get(at)?))) {
            reader.budget.charge_work(1)?;
            if let Some(held) = reader.attribute(field.dict(), field.id(), key)? {
                return Ok(Some((index, held)));
            }
            at = field.parent();
        }
        Ok(None)
    }
}

/// A departure of an action's, as this crate tells one: the kind
/// `pdf-annots` makes of it, as it reads a widget's own.
fn of_action(fault: pdf_semantics::Fault) -> Fault {
    Fault::Annot(fault.into())
}
