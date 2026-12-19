//! A subset's subroutines: the closure's, numbered by Technical Note
//! #5176's §16 (most called first into the cheapest numbers, Tables
//! 24-26), each kept call's number written anew in its least form (#5177,
//! §3.2), each kept program cut at its end; a Font DICT a shared global
//! subroutine calls into kept at its source's numbering; a rewritten
//! program past a charstring's cap refused; and the closure's own numbers
//! as they were.

use core::ops::Range;
use std::collections::HashMap;
use std::vec;
use std::vec::Vec;

use super::super::sites::{FIRST, SITE, Sites};
use super::*;
use crate::charstring::{Marker, NoOutline, Site, SubrRef, Summaries};
use crate::error::Refusal;
use crate::fault::Structure;
use crate::fixture::charstring::{Form, op, places, shortest};
use crate::fixture::charstring::{cid_font as cid_keyed, font as name_keyed};
use crate::limits::{CHARSTRING_BYTES, Exhausted};

use T::In;

/// A subroutine that draws a line its place `i` names, `i % 200 - 100` by
/// `i / 200 - 100`, then returns: each one's bytes its own below 40,000,
/// and the line it draws, so a call that reaches another subroutine draws
/// another line.
fn line(i: usize) -> Vec<u8> {
    let (x, y) = ((i % 200) as i32 - 100, (i / 200) as i32 - 100);
    program(&[N(x), N(y), O(C::Rlineto), O(C::Return)])
}

/// The places of a Subr INDEX of `count` subroutines and its bias, the
/// cheapest first, as Technical Note #5176's Tables 24, 25 and 26 list
/// their "reorder index" rows, each a range typed from its table.
fn table_order(count: usize) -> (u16, Vec<usize>) {
    let (bias, rows): (u16, Vec<Range<usize>>) = if count < 1240 {
        // Table 24: nSubrs < 1240.
        (107, vec![0..215, 215..1239])
    } else if count < 33_900 {
        // Table 25: nSubrs < 33900.
        (1131, vec![1024..1239, 0..1024, 1239..2263, 2263..33_899])
    } else {
        // Table 26: nSubrs >= 33900.
        let rows = vec![
            32_661..32_876,
            31_637..32_661,
            32_876..33_900,
            0..31_637,
            33_900..65_536,
        ];
        (32_768, rows)
    };
    let places = rows.into_iter().flatten().filter(|&i| i < count).collect();
    (bias, places)
}

/// A name-keyed font of `count` subroutines, each a [`line`], local or,
/// where `global`, global: each but `left` called `calls(i)` times, round by
/// round (each called once, then each called twice a second time, ...),
/// the calls spread over glyphs 1 on of 8,000 calls at the most, each
/// number in its least form; and its last glyph calling `left` alone. Gives
/// it, and the glyphs that call all but `left`.
fn counted(
    count: usize,
    calls: &dyn Fn(usize) -> usize,
    left: usize,
    global: bool,
) -> (FontAt, Vec<u16>) {
    let bias = i32::from(crate::font::bias(count));
    let rounds = (0..count).map(calls).max().unwrap_or(0);
    let order: Vec<usize> = (0..rounds)
        .flat_map(|round| (0..count).filter(move |&i| i != left && calls(i) > round))
        .collect();
    let operator = if global { C::Callgsubr } else { C::Callsubr };
    let glyph = |subrs: &[usize]| {
        let calls = subrs
            .iter()
            .map(|&i| [shortest(i as i32 - bias), op(operator)].concat());
        let calls: Vec<u8> = calls.flatten().collect();
        [program(&[N(0), N(0), O(C::Rmoveto)]), calls, vec![14]].concat()
    };
    let mut glyphs = vec![vec![14]];
    glyphs.extend(order.chunks(8000).map(glyph));
    let asked = (1..glyphs.len() as u16).collect();
    glyphs.push(glyph(&[left]));
    let subrs: Vec<Vec<u8>> = (0..count).map(line).collect();
    let built = match global {
        true => name_keyed(glyphs, Vec::new(), subrs),
        false => name_keyed(glyphs, subrs, Vec::new()),
    };
    (built.build(), asked)
}

/// Holds `out`, the subset of `asked` of `built`, a [`counted`] font of
/// `count` subroutines called `calls(i)` times, all but `left` kept, to
/// §16's numbering: its INDEX of the kept count and that count's bias; each
/// subroutine, known by its bytes, at the place [`table_order`] gives the
/// rank of its count, most called first, a tie ranked by its source place's
/// rank in the source's own order; and each glyph's calls written anew,
/// each number in its least form, nothing else of it changed. Gives the
/// kept subroutines' counts, by rank.
fn numbered(
    built: &FontAt,
    out: &[u8],
    (count, calls, left, global): (usize, &dyn Fn(usize) -> usize, usize, bool),
    asked: &[u16],
) -> Vec<usize> {
    let (subset, _) = read(out);
    let subrs = match global {
        true => subset.global_subrs(),
        false => subset.private(0).unwrap().local_subrs().unwrap(),
    };
    let kept = count - 1;
    let (bias, places) = table_order(kept);
    assert_eq!((subrs.index().len(), subrs.bias()), (kept, bias));
    let (_, source_places) = table_order(count);
    let mut source_rank = vec![0; count];
    for (rank, &place) in source_places.iter().enumerate() {
        source_rank[place] = rank;
    }
    let mut ranked: Vec<usize> = (0..count).filter(|&i| i != left).collect();
    ranked.sort_by_key(|&i| (core::cmp::Reverse(calls(i)), source_rank[i]));
    let mut expected = vec![usize::MAX; count];
    for (rank, &i) in ranked.iter().enumerate() {
        expected[i] = places[rank];
    }
    let by_bytes: HashMap<Vec<u8>, usize> = (0..count).map(|i| (line(i), i)).collect();
    for place in 0..kept {
        let i = by_bytes[subrs.index().get(place).unwrap()];
        assert_eq!(expected[i], place, "subroutine {i}, {} calls", calls(i));
    }
    // Each glyph's calls, the source's numbers read and written anew.
    let (source, _) = read(&built.data);
    let source_bias = i32::from(crate::font::bias(count));
    for (new, &gid) in (1..).zip(asked) {
        let program = source.charstring(gid).unwrap();
        let mut rewritten = program[..3].to_vec();
        let mut at = 3;
        while program[at] != 14 {
            let (n, len) = match program[at] {
                28 => (
                    i16::from_be_bytes([program[at + 1], program[at + 2]]) as i32,
                    3,
                ),
                247..=250 => (
                    (program[at] as i32 - 247) * 256 + program[at + 1] as i32 + 108,
                    2,
                ),
                251..=254 => (
                    -(program[at] as i32 - 251) * 256 - program[at + 1] as i32 - 108,
                    2,
                ),
                byte => (byte as i32 - 139, 1),
            };
            let i = (n + source_bias) as usize;
            rewritten.extend(shortest(expected[i] as i32 - i32::from(bias)));
            rewritten.push(program[at + len]);
            at += len + 1;
        }
        rewritten.push(14);
        assert_eq!(subset.charstring(new).unwrap(), rewritten, "glyph {gid}");
    }
    ranked.iter().map(|&i| calls(i)).collect()
}

/// Three counts, so most of §16's sizes hold ties: 3 a subroutine in 21, 2
/// for 8 in 21, 1 for the rest.
fn three(i: usize) -> usize {
    1 + usize::from(i.is_multiple_of(3)) + usize::from(i.is_multiple_of(7))
}

/// At each edge of §16's biases, a subset that keeps 1,239 or 1,240,
/// 33,899 or 33,900 subroutines of one more is numbered by the kept count's
/// table, most called first, each tie by its source place's rank in the
/// source's own order, and every call written anew in its least form: the
/// bias changes for each one-under, from the source's, and every call is
/// re-encoded. Each read back as its source, and a subset of all its
/// glyphs the same bytes, its ties across each size where the reorder
/// index steps down (ordered 214 and 215 under 1,131, and 2,262 and 2,263
/// under 32,768) moved nowhere.
#[test]
fn subroutines_are_numbered_by_section_16_at_each_bias_edge() {
    for (count, global) in [
        (1240, false),
        (1241, false),
        (1240, true),
        (1241, true),
        (33_900, false),
        (33_901, true),
    ] {
        let left = count / 2;
        let (built, asked) = counted(count, &three, left, global);
        let (font, faults) = read(&built.data);
        assert_eq!(faults, []);
        let (out, map) = subset_of(&font, &asked);
        let given = (count, &three as &dyn Fn(usize) -> usize, left, global);
        let counts = numbered(&built, &out, given, &asked);
        let kept = count - 1;
        if kept >= 1240 {
            assert_eq!(counts[214], counts[215], "a tie across ordered 214 and 215");
        }
        if kept >= 33_900 {
            assert_eq!(counts[2262], counts[2263], "a tie across 2,262 and 2,263");
        }
        let unrecorded = held_to(&font, &faults, &out, &map, &asked, true);
        assert_eq!(unrecorded, 0, "{count}");
        let (subset, _) = read(&out);
        let all: Vec<u16> = (0..map.len() as u16).collect();
        let (again, _) = subset_of(&subset, &all);
        assert!(
            again == out,
            "{count}: a subset of the subset moved a subroutine"
        );
    }
}

/// The places §16's order gives at each bias, typed from Tables 24-26: the
/// most called subroutine's number -107 under each bias, the 216th's 108
/// under 107 and -1,131 under the others, the 1,240th's 108 under 1,131 and
/// 32,768, and the 2,264th's -32,768 under 32,768.
#[test]
fn section_16s_tables_give_each_ranks_number() {
    let number = |count: usize, rank: usize| {
        let (bias, places) = table_order(count);
        places[rank] as i32 - i32::from(bias)
    };
    for count in [1239, 1240, 33_899, 33_900] {
        assert_eq!(number(count, 0), -107, "{count}");
        assert_eq!(number(count, 214), 107, "{count}");
    }
    assert_eq!(number(1239, 215), 108);
    assert_eq!(number(1239, 1238), 1131);
    assert_eq!(number(1240, 215), -1131);
    assert_eq!(number(1240, 1238), -108);
    assert_eq!(number(1240, 1239), 108);
    assert_eq!(number(33_899, 2263), 1132);
    assert_eq!(number(33_899, 33_898), 32_767);
    assert_eq!(number(33_900, 215), -1131);
    assert_eq!(number(33_900, 1239), 108);
    assert_eq!(number(33_900, 2262), 1131);
    assert_eq!(number(33_900, 2263), -32_768);
    assert_eq!(number(33_900, 33_899), -1132);
    // And the crate's own order, place by place.
    for count in [1, 215, 216, 1239, 1240, 2263, 2264, 33_899, 33_900, 65_535] {
        let (bias, places) = table_order(count);
        assert_eq!(crate::font::bias(count), bias, "{count}");
        for (rank, &place) in places.iter().enumerate() {
            assert_eq!(
                super::super::subrs::reorder(rank, bias),
                place,
                "{count}: {rank}"
            );
        }
    }
}

/// A Subr INDEX of every count from 0 to 65,536 takes §16's bias for its
/// count, and every subroutine of it is called by a number that's an
/// `i16`, which a charstring writes as an integer (#5177 §3.2), and that
/// the bias brings back to it. The subset's renumbering by the bias places
/// each of the count's ordered subroutines at a place of its own below the
/// count, the most called at the shortest numbers: the first 215 at one
/// byte's, the next 2,048 at two bytes', the rest at three. Every count and
/// every subroutine of it (2^31 of them), with overflow checks on, as the
/// test profile has them; the counts shared out across the machine's
/// cores.
#[test]
fn every_subroutine_of_every_count_is_numbered_within_its_bias() {
    use super::super::subrs::{reorder, size};
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|scope| {
        for thread in 0..threads {
            scope.spawn(move || {
                // The count whose pass last took each place, so that a place
                // two ordered subroutines take under one count is seen
                // without clearing.
                let mut taken = vec![usize::MAX; 65_536];
                for count in (thread..=65_536).step_by(threads) {
                    let bias = crate::font::bias(count);
                    let expected = match count {
                        0..1_240 => 107,
                        1_240..33_900 => 1_131,
                        _ => 32_768,
                    };
                    assert_eq!(bias, expected, "{count}");
                    for i in 0..count {
                        let number = i as i64 - i64::from(bias);
                        assert!(i16::try_from(number).is_ok(), "{count}: {i}");
                        assert_eq!(usize::try_from(number + i64::from(bias)), Ok(i));
                        let place = reorder(i, bias);
                        assert!(place < count, "{count}: {i} at {place}");
                        assert_ne!(taken[place], count, "{count}: {i} at a place taken");
                        taken[place] = count;
                        let shortest = match i {
                            0..215 => 1,
                            215..2_263 => 2,
                            _ => 3,
                        };
                        assert_eq!(size(place as i32 - i32::from(bias)), shortest);
                    }
                }
            });
        }
    });
}

/// Each call the closure's runs tell: its caller, its subroutine and its
/// site, and each program's end with bytes after it.
#[derive(Default)]
struct Calls {
    /// The calls.
    calls: Vec<(Option<SubrRef>, SubrRef, Site)>,
    /// The ends: the program, and where its bytes after it begin.
    ends: Vec<(Option<SubrRef>, usize)>,
}

impl Marker for Calls {
    fn call(
        &mut self,
        caller: Option<SubrRef>,
        callee: SubrRef,
        site: Site,
        _: &mut Budget,
    ) -> Result<(), Exhausted> {
        self.calls.push((caller, callee, site));
        Ok(())
    }

    fn ended(
        &mut self,
        program: Option<SubrRef>,
        at: usize,
        _: &mut Budget,
    ) -> Result<(), Exhausted> {
        self.ends.push((program, at));
        Ok(())
    }
}

/// What the closure of `asked` in `font` tells a [`Calls`].
fn heard(font: &Font<'_>, asked: &[u16]) -> Calls {
    let mut calls = Calls::default();
    let mut summaries = Summaries::new();
    let mut budget = Budget::default();
    let asked = asked.iter().copied();
    let closure = Closure::marked::<NoOutline, _, _, _>(
        font,
        asked,
        &mut calls,
        &mut summaries,
        &mut budget,
        &mut (),
    );
    closure.unwrap().release(&mut budget);
    summaries.release(&mut budget);
    calls
}

/// A call's site is its number token's place in its program and its
/// length, in each of §3.2's forms (1, 2, 3 and 5 bytes, a whole number of
/// the 255 form among them), a global subroutine's local call's too; and a
/// subset writes each anew in its least form, the 255 form's an integer:
/// the glyph's bytes typed by hand.
#[test]
fn a_calls_site_is_its_tokens_place_and_length_in_each_form() {
    let tokens = [
        N(0),
        N(0),
        O(C::Rmoveto),
        In(-107, Form::Byte),
        O(C::Callsubr),
        In(108, Form::Two),
        O(C::Callsubr),
        In(-106, Form::Short),
        O(C::Callsubr),
        In(-105, Form::Fixed),
        O(C::Callsubr),
        In(-107, Form::Short),
        O(C::Callgsubr),
        O(C::Endchar),
    ];
    let global = [In(-107, Form::Byte), O(C::Callsubr), O(C::Return)];
    let glyphs = vec![vec![14], program(&tokens)];
    let built = name_keyed(glyphs, (0..216).map(line).collect(), vec![program(&global)]).build();
    let (font, faults) = read(&built.data);
    assert_eq!(faults, []);
    let at = places(&tokens);
    let site = |token: usize| Site {
        at: at[token],
        len: (at[token + 1] - at[token]) as u8,
    };
    let local = |index| SubrRef::Local { fd: 0, index };
    let calls = heard(&font, &[0, 1]);
    assert_eq!(
        calls.calls,
        [
            (None, local(0), site(3)),
            (None, local(215), site(5)),
            (None, local(1), site(7)),
            (None, local(2), site(9)),
            (None, SubrRef::Global { index: 0 }, site(11)),
            (
                Some(SubrRef::Global { index: 0 }),
                local(0),
                Site { at: 0, len: 1 }
            ),
        ]
    );
    assert_eq!(
        [3, 5, 7, 9, 11].map(|token| site(token).len),
        [1, 2, 3, 5, 3]
    );
    assert!(calls.ends.is_empty());
    // Local 0 is called twice, first; the rest once, in their source
    // order: 1, 2, then 215, a two-byte number's.
    let (out, _) = held_to_source(&built.data, &[1], true);
    let (subset, _) = read(&out);
    let rewritten = [139, 139, 21, 32, 10, 35, 10, 33, 10, 34, 10, 32, 29, 14];
    assert_eq!(subset.charstring(1).unwrap(), rewritten);
    let local = subset.private(0).unwrap().local_subrs().unwrap();
    let kept: Vec<&[u8]> = (0..4).map(|i| local.index().get(i).unwrap()).collect();
    assert_eq!(kept, [line(0), line(1), line(2), line(215)]);
    assert_eq!(local.index().len(), 4);
    let global = subset.global_subrs().index().get(0).unwrap();
    assert_eq!(
        global,
        [32, 10, 11],
        "its local call written anew, the same"
    );
}

/// The bytes after a program's own `endchar` or `return`, which no run
/// reads, are left out, their calls with them, though a call's subroutine
/// there is one the subset leaves out; a lone `endchar` after a call whose
/// subroutine ended the glyph is the program's own last operator, and
/// kept.
#[test]
fn bytes_after_a_programs_end_are_left_out_and_a_lone_last_operator_kept() {
    let after_glyph = [N(-106), O(C::Callsubr), N(1), N(1), O(C::Rlineto)];
    let first = [
        &[
            N(0),
            N(0),
            O(C::Rmoveto),
            N(-107),
            O(C::Callsubr),
            O(C::Endchar),
        ][..],
        &after_glyph,
    ]
    .concat();
    let second = [
        N(0),
        N(0),
        O(C::Rmoveto),
        N(-105),
        O(C::Callsubr),
        O(C::Endchar),
    ];
    let subrs = vec![
        program(&[
            N(1),
            N(2),
            O(C::Rlineto),
            O(C::Return),
            N(-106),
            O(C::Callsubr),
        ]),
        line(1),
        program(&[N(5), N(5), O(C::Rlineto), O(C::Endchar)]),
    ];
    let glyphs = vec![vec![14], program(&first), program(&second)];
    let built = name_keyed(glyphs, subrs, Vec::new()).build();
    let (font, faults) = read(&built.data);
    assert_eq!(faults, [], "the ends are found by a run");
    let calls = heard(&font, &[0, 1, 2]);
    let local = |index| Some(SubrRef::Local { fd: 0, index });
    assert_eq!(calls.ends, [(local(0), 4), (None, 6)]);
    let (out, _) = held_to_source(&built.data, &[1, 2], false);
    let (subset, faults) = read(&out);
    assert_eq!(faults, []);
    assert_eq!(subset.charstring(1).unwrap(), [139, 139, 21, 32, 10, 14]);
    assert_eq!(subset.charstring(2).unwrap(), [139, 139, 21, 33, 10, 14]);
    let local = subset.private(0).unwrap().local_subrs().unwrap();
    assert_eq!(local.index().len(), 2);
    assert_eq!(local.index().get(0).unwrap(), [140, 141, 5, 11]);
    assert_eq!(
        local.index().get(1).unwrap(),
        program(&[N(5), N(5), O(C::Rlineto), O(C::Endchar)])
    );
}

/// A CIDFont of five glyphs, two Font DICTs each of four local
/// subroutines ([`line`]s), glyph `i` taking Font DICT `i % 2`; and a
/// global subroutine calling local 0 of whichever Font DICT runs it. Glyph
/// 1 calls it and local 2, glyph 2 calls it, glyph 3 calls local 1, and
/// glyph 4 nothing: so a subset of glyphs 1 and 2 shares the global
/// subroutine between the two.
pub(super) fn shared() -> FontAt {
    let moved = [N(0), N(0), O(C::Rmoveto)];
    let glyph = |calls: &[T]| program(&[&moved[..], calls, &[O(C::Endchar)]].concat());
    let glyphs = vec![
        vec![14],
        glyph(&[N(-107), O(C::Callgsubr), N(-105), O(C::Callsubr)]),
        glyph(&[N(-107), O(C::Callgsubr)]),
        glyph(&[N(-106), O(C::Callsubr)]),
        glyph(&[]),
    ];
    let global = vec![program(&[N(-107), O(C::Callsubr), O(C::Return)])];
    cid_keyed(glyphs, (0..4).map(line).collect(), global).build()
}

/// A Private DICT whose Local Subrs no shared global subroutine calls is
/// renumbered on its own, while those a shared one calls keep their
/// INDEXes' numbers: [`shared`]'s global subroutine, shared by glyphs 1
/// and 2, of Font DICTs 1 and 0, and a third Font DICT, whose glyph 3
/// calls its local subroutine 1 alone.
#[test]
fn local_subrs_no_shared_global_subroutine_calls_are_renumbered_alone() {
    let moved = [N(0), N(0), O(C::Rmoveto)];
    let glyph = |calls: &[T]| program(&[&moved[..], calls, &[O(C::Endchar)]].concat());
    let glyphs = vec![
        vec![14],
        glyph(&[N(-107), O(C::Callgsubr)]),
        glyph(&[N(-107), O(C::Callgsubr)]),
        glyph(&[N(-106), O(C::Callsubr)]),
    ];
    let global = vec![program(&[N(-107), O(C::Callsubr), O(C::Return)])];
    let mut font = cid_keyed(glyphs, (0..4).map(line).collect(), global);
    let cid = font.cid.as_mut().unwrap();
    cid.font_dicts.push(cid.font_dicts[0].clone());
    cid.fd_select = Some(crate::fixture::fd_select_0(&[0, 1, 0, 2]));
    let built = font.build();
    let (out, _) = held_to_source(&built.data, &[1, 2, 3], false);
    let (subset, faults) = read(&out);
    assert_eq!(faults, []);
    let counts = [0, 1, 2].map(|fd| locals(&subset, fd).len());
    assert_eq!(counts, [4, 4, 1]);
    assert_eq!(locals(&subset, 2)[0], line(1));
}

/// The Local Subr INDEX of `font`'s Font DICT `fd`, each subroutine's
/// bytes; empty where it has none.
fn locals(font: &Font<'_>, fd: usize) -> Vec<Vec<u8>> {
    let local = font.private(fd).and_then(|private| private.local_subrs());
    let index = local.map(|local| *local.index());
    (index.iter())
        .flat_map(|index| (0..index.len()).map(|i| index.get(i).unwrap().to_vec()))
        .collect()
}

/// Where a global subroutine calls the Local Subrs of two Font DICTs, one
/// token can't hold two numberings: each Font DICT a global subroutine
/// calls into keeps its source's numbering, each subroutine the subset
/// leaves out a lone `return`, and every glyph reads back as its source.
/// Where it calls into one alone, that one's are renumbered as any; and a
/// Private DICT that keeps no local subroutine has no `Subrs`.
#[test]
fn a_shared_global_subroutines_font_dicts_keep_their_numbering() {
    let built = shared();
    let ret = vec![11];
    // Shared: both kept at their places.
    let (out, _) = held_to_source(&built.data, &[1, 2], true);
    let (subset, _) = read(&out);
    let (font, _) = read(&built.data);
    let closure = font
        .closure(&[0, 1, 2], &mut Budget::default(), ())
        .unwrap();
    assert_eq!(closure.shared_global_subrs().collect::<Vec<_>>(), [0]);
    assert_eq!(
        locals(&subset, 0),
        [line(0), ret.clone(), ret.clone(), ret.clone()]
    );
    assert_eq!(
        locals(&subset, 1),
        [line(0), ret.clone(), line(2), ret.clone()]
    );
    // Not shared: Font DICT 1's three kept, renumbered; 0's dropped.
    let (out, map) = held_to_source(&built.data, &[1, 3], true);
    assert_eq!(map, [0, 1, 3]);
    let (subset, _) = read(&out);
    assert_eq!(subset.fd_count(), 2);
    assert_eq!(locals(&subset, 1), [line(0), line(1), line(2)]);
    // Glyph 4 calls nothing: Font DICT 0's Private has no Subrs.
    let (out, _) = held_to_source(&built.data, &[4], true);
    let (subset, _) = read(&out);
    assert_eq!(subset.fd_count(), 1);
    let private = subset.private(0).unwrap();
    assert!(private.local_subrs().is_none());
    assert!(private.dict().get(D::Subrs).is_none());
    assert_eq!(subset.global_subrs().index().len(), 0);
}

/// Glyph 2's 430 calls of local subroutines 1 to 215, twice each: they take
/// the 215 one-byte numbers in a subset, and local 0, called once, the
/// first two-byte one.
fn called_twice() -> Vec<u8> {
    let calls: Vec<T> = (1..=215)
        .flat_map(|i| [N(i - 107), O(C::Callsubr)])
        .collect();
    program(
        &[
            &[N(0), N(0), O(C::Rmoveto)][..],
            &calls,
            &calls,
            &[O(C::Endchar)],
        ]
        .concat(),
    )
}

/// `n` lines of 1 by 1, 3 bytes each.
fn padding(n: usize) -> Vec<T> {
    (0..n).flat_map(|_| [N(1), N(1), O(C::Rlineto)]).collect()
}

/// Subsets `built` to `asked` under caps of `cap` bytes a charstring: the
/// error, `out`, and whether the working memory held after is what the
/// read held.
fn capped(built: &FontAt, asked: &[u16], cap: usize) -> (Result<(), Error>, Vec<u8>, bool) {
    let mut budget = Budget::default();
    let caps = Caps::DEFAULT.with_charstring_bytes(cap);
    let (font, _) = read_with(&built.data, caps, &mut budget);
    let mut out = vec![7];
    let made = font.subset(asked, Keying::Source, &mut budget, (), &mut out);
    let made = made.map(|subset| subset.release(&mut budget));
    (made, out, budget.working_used() == font.held())
}

/// A rewritten program a byte past a charstring's cap, through `Caps`, is
/// refused, `out` and the working memory as they were: a glyph's naming
/// it, its first byte its place; a subroutine's naming it, its first byte,
/// and the first glyph whose run reached it. At the cap, it's written.
#[test]
fn a_rewritten_program_past_the_cap_is_too_long() {
    // Glyph 1 calls local 0 by a one-byte number, which becomes two.
    let ending = [N(-107), O(C::Callsubr), O(C::Endchar)];
    let tokens = [&[N(0), N(0), O(C::Rmoveto)][..], &padding(331), &ending].concat();
    let glyphs = vec![vec![14], program(&tokens), called_twice()];
    let built = name_keyed(glyphs, (0..216).map(line).collect(), Vec::new()).build();
    let len = program(&tokens).len();
    assert_eq!(len, 999);
    let (made, out, held) = capped(&built, &[1, 2], len);
    let at = built.charstrings.objects[1];
    let place = Place::new(Structure::CharStringsIndex, at).with_glyph(1);
    let why = Refusal::TooLong { bytes: len + 1 };
    let refused = Error::Charstring {
        glyph: 1,
        subr: None,
        place,
        why,
    };
    assert_eq!((made, out, held), (Err(refused), vec![7], true));
    let (made, _, held) = capped(&built, &[1, 2], len + 1);
    assert_eq!((made, held), (Ok(()), true));

    // Local 216 calls local 0 so, and glyph 3 is the first to run it.
    let mut subrs: Vec<Vec<u8>> = (0..216).map(line).collect();
    let tokens = [&padding(331)[..], &[N(-107), O(C::Callsubr), O(C::Return)]].concat();
    subrs.push(program(&tokens));
    let len = program(&tokens).len();
    let moved = [N(0), N(0), O(C::Rmoveto)];
    let glyphs = vec![
        vec![14],
        program(&[&moved[..], &[O(C::Endchar)]].concat()),
        called_twice(),
        program(&[&moved[..], &[N(109), O(C::Callsubr), O(C::Endchar)]].concat()),
    ];
    let built = name_keyed(glyphs, subrs, Vec::new()).build();
    let (made, out, held) = capped(&built, &[1, 2, 3], len);
    let at = built.subrs.as_ref().unwrap().objects[216];
    let place = Place::new(Structure::LocalSubrIndex, at).with_glyph(3);
    let subr = Some(SubrRef::Local { fd: 0, index: 216 });
    let why = Refusal::TooLong { bytes: len + 1 };
    let refused = Error::Charstring {
        glyph: 3,
        subr,
        place,
        why,
    };
    assert_eq!((made, out, held), (Err(refused), vec![7], true));
    let (made, _, held) = capped(&built, &[1, 2, 3], len + 1);
    assert_eq!((made, held), (Ok(()), true));
    assert_eq!(CHARSTRING_BYTES, 65_535);
}

/// The [`Sites`] a subset keeps, with the working memory held when it's
/// first told a call: what a subset's first site is charged on top of.
struct Probe<'s> {
    /// The sites.
    sites: &'s mut Sites,
    /// The working memory held when the first call was told.
    first: Option<usize>,
}

impl Marker for Probe<'_> {
    fn glyph(&mut self, gid: u16) {
        self.sites.glyph(gid);
    }

    fn call(
        &mut self,
        caller: Option<SubrRef>,
        callee: SubrRef,
        site: Site,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        self.first.get_or_insert(budget.working_used());
        self.sites.call(caller, callee, site, budget)
    }

    fn ended(
        &mut self,
        program: Option<SubrRef>,
        at: usize,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        self.first.get_or_insert(budget.working_used());
        self.sites.ended(program, at, budget)
    }
}

/// A site's table is charged before it's kept: a subset whose working
/// memory is a byte short of its first block is refused there, the
/// machine carrying the hook's failure out, `out` and the working memory
/// as they were; with the byte, it's past it.
#[test]
fn a_sites_memory_a_byte_short_is_refused() {
    for (built, asked) in [(named(), vec![1, 2, 5]), (cid(), vec![1, 2])] {
        let mut budget = Budget::default();
        let (font, _) = read_with(&built.data, Caps::DEFAULT, &mut budget);
        let asked_all = core::iter::once(0).chain(asked.iter().copied());
        let taken = taken(&font, asked_all.clone(), &mut budget).unwrap();
        let mut sites = Sites::new(&font, false, taken, &mut budget).unwrap();
        let mut probe = Probe {
            sites: &mut sites,
            first: None,
        };
        let mut summaries = Summaries::new();
        let closure = Closure::marked::<NoOutline, _, _, _>(
            &font,
            asked_all,
            &mut probe,
            &mut summaries,
            &mut budget,
            &mut (),
        );
        let used = probe.first.unwrap();
        let _ = closure.unwrap();
        let block = FIRST * SITE;
        for limit in [used + block - 1, used + block] {
            let mut budget = Budget::new(Limits::DEFAULT.with_working(limit));
            let (font, _) = read_with(&built.data, Caps::DEFAULT, &mut budget);
            let mut out = vec![7];
            let made = font.subset(&asked, Keying::Source, &mut budget, (), &mut out);
            let first = Exhausted::Working {
                used,
                requested: block,
                limit,
            };
            match made {
                Err(Error::Exhausted(exhausted)) if limit < used + block => {
                    assert_eq!(exhausted, first);
                    assert_eq!(out, [7]);
                    assert_eq!(budget.working_used(), font.held());
                }
                Err(Error::Exhausted(exhausted)) => assert_ne!(exhausted, first),
                Ok(subset) => subset.release(&mut budget),
                Err(error) => panic!("{error}"),
            }
        }
    }
}

/// `Font::closure`'s work and the memory it holds, and `Font::glyph`'s work,
/// on each fixture of each kind, as they were before a subset kept sites:
/// a closure's marker that charges nothing charges nothing.
#[test]
fn the_closures_and_the_glyphs_numbers_are_as_they_were() {
    let pinned: [(FontAt, [u64; 4], usize, &[u64]); 2] = [
        (
            named(),
            [31, 42, 67, 104],
            84,
            &[2, 16, 19, 16, 4, 19, 7, 9, 7],
        ),
        (
            cid(),
            [41, 72, 69, 108],
            188,
            &[2, 13, 15, 7, 12, 2, 12, 19],
        ),
    ];
    for (built, works, held, glyphs) in pinned {
        let (font, _) = read(&built.data);
        let count = font.glyph_count() as u16;
        for (set, work) in sets(count).iter().zip(works) {
            let mut budget = Budget::default();
            let closure = font
                .closure(&[&[0], &set[..]].concat(), &mut budget, ())
                .unwrap();
            assert_eq!(
                (budget.work_used(), closure.held()),
                (work, held),
                "{set:?}"
            );
            closure.release(&mut budget);
        }
        for (gid, &work) in (0..count).zip(glyphs) {
            let mut budget = Budget::default();
            font.glyph(gid, &mut budget, ()).unwrap();
            assert_eq!(budget.work_used(), work, "glyph {gid}");
        }
    }
}

/// A name-keyed font of 40 glyphs and of 300 local and 300 global
/// subroutines ([`line`]s), each glyph calling 1 to 24 of each, seeded: a
/// subset of any glyphs renumbers both INDEXes, most called first.
pub(super) fn renumbered() -> FontAt {
    let mut state = 0x5EED_C0FF_EE00_0F0F_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut glyphs = vec![vec![14]];
    for _ in 1..40 {
        let mut tokens = vec![N(0), N(0), O(C::Rmoveto)];
        for _ in 0..1 + next() % 24 {
            // Small places, called more often, more of them.
            let local = (next() % 300).min(next() % 300) as i32;
            tokens.extend([N(local - 107), O(C::Callsubr)]);
            let global = (next() % 300) as i32;
            tokens.extend([N(global - 107), O(C::Callgsubr)]);
        }
        tokens.push(O(C::Endchar));
        glyphs.push(program(&tokens));
    }
    let subrs: Vec<Vec<u8>> = (0..300).map(line).collect();
    name_keyed(glyphs, subrs.clone(), subrs).build()
}

/// The renumbered fixture's subsets keep the closure's subroutines and
/// read back as their source, and one of its glyphs, a few, half and all,
/// each a subset again whole the same bytes.
#[test]
fn a_renumbered_fonts_subsets_read_back_as_its_source() {
    let built = renumbered();
    let (font, faults) = read(&built.data);
    assert_eq!(faults, []);
    let mut moved = 0;
    for set in sets(40) {
        let (out, map) = held_to_source(&built.data, &set, true);
        let (subset, _) = read(&out);
        let all: Vec<u16> = (0..map.len() as u16).collect();
        let (again, _) = subset_of(&subset, &all);
        assert_eq!(again, out, "{set:?}");
        for (new, &gid) in (0..).zip(&map) {
            moved += usize::from(subset.charstring(new) != font.charstring(gid));
        }
    }
    assert!(moved > 40, "{moved} glyphs' calls written anew");
}

/// A CIDFont of `fds` Font DICTs, each with a Private DICT and Local Subrs
/// of 2,000 lone `return`s, whose glyph 1, of the first Font DICT with
/// `.notdef`, calls the first's subroutine 0; glyphs 2 and 3 take the
/// second, and no glyph the rest.
fn untaken(fds: usize) -> FontAt {
    let subrs = vec![vec![11]; 2000];
    let private = vec![entry(&[500], D::DefaultWidthX)];
    let font_dicts = (0..fds)
        .map(|_| crate::fixture::FontDict::of(private.clone(), subrs.clone()))
        .collect();
    // Under 2,000 subroutines' bias, 1,131, subroutine 0 is -1,131.
    let glyph = program(&[
        N(0),
        N(0),
        O(C::Rmoveto),
        N(-1131),
        O(C::Callsubr),
        O(C::Endchar),
    ]);
    Built {
        charstrings: vec![vec![14], glyph, vec![14], vec![14]],
        cid: Some(crate::fixture::Cid {
            fd_array_entry: true,
            font_dicts,
            fd_select: Some(crate::fixture::fd_select_3(&[(0, 0), (2, 1)], 4)),
        }),
        ..Built::cid()
    }
    .build()
}

/// A subset's tables are made for the Font DICTs its glyphs take, not for
/// every one its font has: a CIDFont of 64 Font DICTs subset to one glyph
/// of the first spends, beside its closure, what one of 2 does, but for a
/// unit of work and a slot of its numberings' table (some 140 bytes) a
/// Font DICT more, where every program's row, the grouping and the
/// numberings, made for each, took some 32 KB and 5,000 units a Font DICT;
/// and writes the same bytes.
#[test]
fn a_subsets_tables_are_of_the_font_dicts_its_glyphs_take() {
    let spends = |fds: usize| -> (u64, i64, Vec<u8>) {
        let built = untaken(fds);
        let (font, faults) = read(&built.data);
        assert_eq!(faults, []);
        let mut budget = Budget::default();
        let closure = font.closure(&[0, 1], &mut budget, ()).unwrap();
        assert_eq!(closure.local_subrs(0).collect::<Vec<_>>(), [0]);
        let closure_spent = (budget.work_used(), budget.working_peak());
        closure.release(&mut budget);
        let mut budget = Budget::default();
        let mut out = Vec::new();
        let made = font.subset(&[1], Keying::Source, &mut budget, (), &mut out);
        let spent = (budget.work_used(), budget.working_peak());
        made.unwrap().release(&mut budget);
        assert_eq!(budget.working_used(), 0);
        let work = spent.0 - closure_spent.0;
        let peak = spent.1 as i64 - closure_spent.1 as i64;
        (work, peak, out)
    };
    let (work, peak, out) = spends(2);
    let (more_work, more_peak, more_out) = spends(64);
    assert!(more_work <= work + 62, "{more_work} units, of {work}");
    assert!(more_peak <= peak + 62 * 256, "{more_peak} bytes, of {peak}");
    assert_eq!(more_out, out, "the same subset");
}

/// The sites, their grouping and the renumbering made of them, as their
/// `Debug`s tell them, each holding what it was charged: the sites' rows
/// and their table, which doubles from [`FIRST`] as it grows; the
/// grouping's tables, once the sites' table is given back. A program's
/// end is a site once, however many runs end there: [`renumbered`]'s
/// glyphs, all kept, call its subroutines from many places.
#[test]
fn the_sites_and_what_is_made_of_them_hold_what_they_were_charged() {
    let built = renumbered();
    let mut budget = Budget::default();
    let (font, _) = read_with(&built.data, Caps::DEFAULT, &mut budget);
    let gids = 0..u16::try_from(font.glyph_count()).unwrap();
    let taken = taken(&font, gids.clone(), &mut budget).unwrap();
    let before = budget.working_used();
    let mut sites = Sites::new(&font, false, taken, &mut budget).unwrap();
    let rows = budget.working_used() - before;
    let mut summaries = Summaries::new();
    let closure = Closure::marked::<NoOutline, _, _, _>(
        &font,
        gids,
        &mut sites,
        &mut summaries,
        &mut budget,
        &mut (),
    )
    .unwrap();
    summaries.release(&mut budget);
    let mut table = FIRST;
    while table < 1038 {
        table *= 2;
    }
    let held = budget.working_used() - before - closure.held();
    assert_eq!(held, rows + SITE * table);
    assert_eq!(
        format!("{sites:?}"),
        format!("Sites {{ programs: 640, sites: 1038, held: {held}, .. }}")
    );
    let grouped = sites.group(&mut budget).unwrap();
    let held = budget.working_used() - before - closure.held();
    assert_eq!(
        format!("{grouped:?}"),
        format!("Grouped {{ programs: 640, sites: 1038, held: {held}, .. }}")
    );
    let kept: Vec<u16> = closure.glyphs().collect();
    let programs = Renumbered::new(&font, &closure, grouped, &kept, &mut budget).unwrap();
    let global = "Numbering { fd: None, source: 300, subset: 246, bias: 107, data: 984 }";
    assert_eq!(
        format!("{programs:?}"),
        format!(
            "Renumbered {{ grouped: Grouped {{ programs: 640, sites: 1038, held: {held}, .. }}, \
             global: {global}, locals: 1, glyphs: 40, .. }}"
        )
    );
}

/// A program's end before bytes it leaves unread is one site however many
/// runs reach it: here a subroutine of a `return` and an `endchar` after
/// it, run twice, from two depths of the stack, so that its second run
/// takes no summary of its first.
#[test]
fn a_programs_end_is_one_site_however_many_runs_reach_it() {
    let calls = [N(-107), O(C::Callsubr), N(5), N(-107), O(C::Callsubr)];
    let glyph = program(&[&calls[..], &[O(C::Endchar)]].concat());
    let returns = program(&[O(C::Return), O(C::Endchar)]);
    let built = name_keyed(vec![vec![14], glyph], vec![returns], vec![]).build();
    let mut budget = Budget::default();
    let (font, _) = read_with(&built.data, Caps::DEFAULT, &mut budget);
    let taken = taken(&font, 0..2, &mut budget).unwrap();
    let mut sites = Sites::new(&font, false, taken, &mut budget).unwrap();
    let mut summaries = Summaries::new();
    let _ = Closure::marked::<NoOutline, _, _, _>(
        &font,
        0..2,
        &mut sites,
        &mut summaries,
        &mut budget,
        &mut (),
    )
    .unwrap();
    // Glyph 1's two calls, and the subroutine's end, once.
    let debug = format!("{sites:?}");
    assert!(
        debug.starts_with("Sites { programs: 3, sites: 3,"),
        "{debug}"
    );
}
