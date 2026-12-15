//! Color space preparation and evaluation to normalized sRGB (`[f32; 3]` / `[u8; 3]`),
//! supporting both strict ISO 32000-2 (`Rules::Iso`) and PDFium (`Rules::Pdfium`, as of
//! chromium/8152) policies.

use std::fmt;
#[cfg(feature = "icc")]
use std::sync::{Arc, Mutex, OnceLock};

use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::Budget;
use pdf_objects::{Object, ObjectId, Resolve, Rules, Span, Streams, Unreadable};

use crate::cmyk_lut::pdfium_cmyk_to_srgb;
use crate::fault::Fault;
use crate::function::{Function, clamp_pair};
use crate::limits::Caps;
use crate::resources::Spaces;
use crate::space::{
    Cie, Colorant, DeviceN, Family, Icc, Indexed, LookupError, Separation, Space, table_90_decode,
};
#[cfg(feature = "icc")]
use crate::walk::{StreamDecodeErr, decode_held};

const D65_WHITE: [f32; 3] = [0.950_47, 1.0, 1.088_83];

/// Options controlling how [`PreparedSpace`] resolves defaults and evaluates colors.
#[derive(Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct EvalOptions<'o> {
    /// Reading/evaluation policy:
    /// - [`Rules::Iso`]: applies `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` (§8.6.5.6),
    ///   optional destination `/OutputIntents` ICC profile (§14.11.5), `CalGray` `/Gamma` +
    ///   `/WhitePoint`, ISO §10.4.2.5 unprofiled CMYK (`1 - min(1, C + K)`), and `Separation /All`
    ///   neutral tint `1 - t`.
    /// - [`Rules::Pdfium`]: reproduces PDFium as of chromium/8152 (`AdobeCMYK_to_sRGB`, direct
    ///   `CalGray` passthrough, ignoring `/Default*` and `/OutputIntents`, and running
    ///   `Separation /All`'s tint transform).
    pub rules: Rules,
    /// Optional `/DefaultGray` space from the active `/Resources` `/ColorSpace` dictionary.
    pub default_gray: Option<&'o Object>,
    /// Optional `/DefaultRGB` space from the active `/Resources` `/ColorSpace` dictionary.
    pub default_rgb: Option<&'o Object>,
    /// Optional `/DefaultCMYK` space from the active `/Resources` `/ColorSpace` dictionary.
    pub default_cmyk: Option<&'o Object>,
    /// Optional decoded ICC profile bytes from the document's `/OutputIntents`
    /// `/DestOutputProfile` (used under `Rules::Iso` when the `icc` feature is enabled).
    pub output_intent_profile: Option<&'o [u8]>,
}

/// Bounds `output_intent_profile` to its byte length so `Debug` never prints a whole ICC profile.
impl fmt::Debug for EvalOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct ProfileLen(usize);
        impl fmt::Debug for ProfileLen {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{} bytes", self.0)
            }
        }
        f.debug_struct("EvalOptions")
            .field("rules", &self.rules)
            .field("default_gray", &self.default_gray)
            .field("default_rgb", &self.default_rgb)
            .field("default_cmyk", &self.default_cmyk)
            .field(
                "output_intent_profile",
                &self.output_intent_profile.map(|p| ProfileLen(p.len())),
            )
            .finish()
    }
}

/// [`EvalOptions::ISO`], ISO 32000-2's rules, as every library crate of the family reads by
/// default; a viewer asks for [`EvalOptions::PDFIUM`].
impl Default for EvalOptions<'_> {
    fn default() -> Self {
        EvalOptions::ISO
    }
}

impl<'o> EvalOptions<'o> {
    /// Strict ISO 32000-2 evaluation options without resource-level default overrides.
    pub const ISO: EvalOptions<'static> = EvalOptions {
        rules: Rules::Iso,
        default_gray: None,
        default_rgb: None,
        default_cmyk: None,
        output_intent_profile: None,
    };

    /// Viewer-compatible PDFium (`chromium/8152`) evaluation options.
    pub const PDFIUM: EvalOptions<'static> = EvalOptions {
        rules: Rules::Pdfium,
        default_gray: None,
        default_rgb: None,
        default_cmyk: None,
        output_intent_profile: None,
    };

    /// Creates options for `rules`, populating `/DefaultGray`, `/DefaultRGB`, and `/DefaultCMYK`
    /// from `spaces` when `rules == Rules::Iso`.
    #[must_use]
    pub fn from_spaces(rules: Rules, spaces: Option<Spaces<'o>>) -> EvalOptions<'o> {
        let lookup = |name: &[u8]| spaces.and_then(|s| s.get(name)).map(|n| n.value);
        EvalOptions {
            rules,
            default_gray: (rules == Rules::Iso)
                .then(|| lookup(b"DefaultGray"))
                .flatten(),
            default_rgb: (rules == Rules::Iso)
                .then(|| lookup(b"DefaultRGB"))
                .flatten(),
            default_cmyk: (rules == Rules::Iso)
                .then(|| lookup(b"DefaultCMYK"))
                .flatten(),
            output_intent_profile: None,
        }
    }
}

/// Output produced by evaluating a color in a [`PreparedSpace`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Paint {
    /// Visible color in normalized sRGB (`0.0..=1.0` per channel).
    Srgb([f32; 3]),
    /// Special `Separation /None` (or all-`/None` `DeviceN`): marks nothing, leaving the backdrop
    /// unchanged (ISO 32000-2, §8.6.6.4).
    None,
}

impl Paint {
    /// Returns `[R, G, B]` in `0.0..=1.0`, or `Option::None` for [`Paint::None`].
    #[must_use]
    pub const fn srgb(self) -> Option<[f32; 3]> {
        match self {
            Paint::Srgb(rgb) => Some(rgb),
            Paint::None => Option::None,
        }
    }

    /// Quantizes [`Paint::Srgb`] to `sRGB8` (`0..=255`), returning `Option::None` for
    /// [`Paint::None`].
    #[must_use]
    pub fn srgb8(self) -> Option<[u8; 3]> {
        self.srgb().map(quantize_srgb8)
    }

    /// Quantizes [`Paint::Srgb`] to `sRGB8`, returning `backdrop` for [`Paint::None`].
    #[must_use]
    pub fn srgb8_over(self, backdrop: [u8; 3]) -> [u8; 3] {
        self.srgb8().unwrap_or(backdrop)
    }
}

#[inline]
fn quantize_srgb8(rgb: [f32; 3]) -> [u8; 3] {
    let ch = |v: f32| -> u8 {
        if v.is_finite() {
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            0
        }
    };
    [ch(rgb[0]), ch(rgb[1]), ch(rgb[2])]
}

#[inline]
fn quantize_u8(v: f32) -> u8 {
    if v.is_finite() {
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        0
    }
}

/// A compiled, thread-safe (`Send + Sync + Clone`) color space evaluator.
///
/// Decodes lookup tables, tint-transform functions, and (with `feature = "icc"`) ICC profiles once
/// at preparation time so per-pixel / per-scanline evaluation performs zero object lookups and
/// needs no budget. When the `icc` feature is disabled, `ICCBased` spaces
/// silently evaluate through their `/Alternate` (or `/N` device space) without emitting
/// [`Fault::IccProfile`].
#[derive(Clone)]
pub struct PreparedSpace {
    family: Family,
    components: u32,
    decode_ranges: Option<Vec<(f64, f64)>>,
    kind: PreparedKind,
}

#[derive(Clone)]
enum PreparedKind {
    DeviceGray,
    DeviceRGB,
    DeviceCMYK {
        rules: Rules,
    },
    Defaulted {
        rules: Rules,
        target: Box<PreparedSpace>,
        unprofiled: Box<PreparedSpace>,
    },
    CalGray {
        rules: Rules,
        white: [f32; 3],
        gamma: f32,
    },
    CalRGB {
        white: [f32; 3],
        gamma: [f32; 3],
        matrix: [f32; 9],
    },
    Lab {
        rules: Rules,
        white: [f32; 3],
        range: [f32; 4],
    },
    #[cfg(feature = "icc")]
    Icc {
        n: u32,
        is_lab_pcs_input: bool,
        only_iso: bool,
        rules: Rules,
        range: Vec<(f32, f32)>,
        transform: Arc<moxcms::TransformF32Executor>,
        fallback: Box<PreparedSpace>,
    },
    IccFallback {
        fallback: Box<PreparedSpace>,
    },
    Indexed {
        hival: u8,
        base_ranges: Vec<(f32, f32)>,
        table: Vec<u8>,
        base: Box<PreparedSpace>,
    },
    SeparationNone,
    SeparationAll {
        rules: Rules,
        tint_fallback: Option<(Function, Box<PreparedSpace>)>,
    },
    Tint {
        rules: Rules,
        all_none: bool,
        tint: Function,
        alternate: Box<PreparedSpace>,
    },
}

impl fmt::Debug for PreparedSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedSpace")
            .field("family", &self.family)
            .field("components", &self.components)
            .finish_non_exhaustive()
    }
}

impl PreparedSpace {
    /// Reads `value` as a [`Space`] and prepares it for color evaluation under `options`, spending
    /// `budget` as [`Space::read`] and [`Function::read`] do: a unit of work for each object
    /// looked up, and a lookup table and each function kept charged its bytes to the memory, the
    /// space holding them; a profile's stream is charged to the memory while its transform is
    /// made and given back then, and to the work, a unit each
    /// [`WORK_BYTES`](pdf_objects::limits::WORK_BYTES), as a function's stream is; one stream
    /// comes to at most [`Budget::stream_limit`]. So what's left charged is what the space
    /// holds, for a caller to give back once it lets the space go.
    ///
    /// Returns `Ok(None)` for `Pattern` spaces (which carry no standalone color conversion) or
    /// spaces that cannot be loaded. Passing `&mut ()` produces the exact same result as passing
    /// an active fault sink.
    ///
    /// # Errors
    ///
    /// Propagates [`Unreadable`] for non-recoverable reader failures: an object that doesn't
    /// read for any reason but `Why::Damaged` (`Why::Filter`, an object in an object stream
    /// through a filter the reader doesn't take, `Why::Bounds`, `Why::Capped`, `Why::Locked`,
    /// `Why::Source`), and a stream's data that doesn't for any but `Why::Damaged`,
    /// `Why::Filter` and `Why::Limit`, which it goes without (`Why::Bounds`, `Why::Capped`,
    /// `Why::Locked`, `Why::Source`, `Why::Detached`).
    pub fn prepare<'o, O, S>(
        objects: O,
        value: &'o Object,
        options: &EvalOptions<'o>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<PreparedSpace>, Unreadable>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        Self::prepare_under(objects, value, options, Caps::DEFAULT, budget, sink)
    }

    /// [`PreparedSpace::prepare`], under `caps`.
    pub(crate) fn prepare_under<'o, O, S>(
        objects: O,
        value: &'o Object,
        options: &EvalOptions<'o>,
        caps: Caps,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<PreparedSpace>, Unreadable>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        let Some(space) = Space::read_under(objects, value, caps, budget, sink)? else {
            return Ok(None);
        };
        PrepCtx {
            objects,
            options,
            caps,
            budget,
            sink,
        }
        .build(&space, 0, true)
    }

    /// Prepares an already-parsed [`Space`] for color evaluation, spending `budget` as
    /// [`PreparedSpace::prepare`] does.
    ///
    /// # Errors
    ///
    /// Propagates [`Unreadable`] for non-recoverable reader failures.
    pub fn from_space<'o, O, S>(
        objects: O,
        space: &Space<'o>,
        options: &EvalOptions<'o>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<PreparedSpace>, Unreadable>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        PrepCtx {
            objects,
            options,
            caps: Caps::DEFAULT,
            budget,
            sink,
        }
        .build(space, 0, true)
    }

    /// Prepares an `ICCBased` space directly from raw ICC profile bytes and channel count `n`
    /// (`1`, `3`, or `4`), without requiring an indirect PDF stream [`ObjectId`].
    ///
    /// Used for ICC profiles embedded inside image containers (such as JP2 `colr` boxes). When
    /// `profile` is invalid or the `icc` feature is disabled, falls back to the unprofiled device
    /// space for `n` (emitting [`Fault::IccProfile`] when `icc` is enabled and `profile` fails to
    /// parse, or is longer than `budget`'s [`stream_bytes`](Budget::stream_bytes)). Returns
    /// `None` if `n` is not `1`, `3`, or `4`.
    pub fn from_icc_bytes<S: Sink<Fault> + ?Sized>(
        profile: &[u8],
        n: u32,
        options: &EvalOptions<'_>,
        budget: &Budget,
        sink: &mut S,
    ) -> Option<PreparedSpace> {
        if !matches!(n, 1 | 3 | 4) {
            return None;
        }
        let decode_ranges = Some(vec![(0.0, 1.0); n as usize]);
        let fallback = unprofiled_device_space(n, options.rules);

        #[cfg(feature = "icc")]
        {
            if let Some((transform, is_lab)) = open_icc_transform(profile, n, budget.stream_bytes())
            {
                return Some(PreparedSpace {
                    family: Family::ICCBased,
                    components: n,
                    decode_ranges,
                    kind: PreparedKind::Icc {
                        n,
                        is_lab_pcs_input: is_lab,
                        only_iso: false,
                        rules: options.rules,
                        range: vec![(0.0, 1.0); n as usize],
                        transform,
                        fallback: Box::new(fallback),
                    },
                });
            }
            if sink.wants() {
                sink.fault(Place::new(None, None), Fault::IccProfile);
            }
        }
        #[cfg(not(feature = "icc"))]
        let _ = (profile, budget, sink);

        Some(PreparedSpace {
            family: Family::ICCBased,
            components: n,
            decode_ranges,
            kind: PreparedKind::IccFallback {
                fallback: Box::new(fallback),
            },
        })
    }

    /// The prepared space's [`Family`].
    #[must_use]
    pub const fn family(&self) -> Family {
        self.family
    }

    /// Number of input components expected by [`Self::eval`].
    #[must_use]
    pub const fn components(&self) -> u32 {
        self.components
    }

    /// Underlying base [`PreparedSpace`] when `self.family()` is [`Family::Indexed`], or `None`
    /// otherwise.
    #[must_use]
    pub fn base_space(&self) -> Option<&PreparedSpace> {
        match &self.kind {
            PreparedKind::Indexed { base, .. } => Some(base),
            _ => None,
        }
    }

    /// Component `(min, max)` decode ranges for non-`Indexed` spaces, or `None` for `Indexed`.
    #[must_use]
    pub fn decode_ranges(&self) -> Option<&[(f64, f64)]> {
        self.decode_ranges.as_deref()
    }

    /// Pre-resolved default `/Decode` intervals `(min, max)` for an image of
    /// `bits_per_component` (`1..=32`) in this space (ISO 32000-2, Table 90).
    #[must_use]
    pub fn default_decode(&self, bits_per_component: u8) -> Option<Vec<(f64, f64)>> {
        table_90_decode(
            self.family,
            Some(self.components),
            bits_per_component,
            self.decode_ranges.as_deref(),
        )
    }

    /// Evaluates `components` (`len >= self.components()`) to [`Paint`].
    #[must_use]
    pub fn eval(&self, components: &[f32]) -> Option<Paint> {
        self.eval_inner(components, None)
    }

    /// Evaluates `components` (`len >= self.components()`) to [`Paint`], overriding the active
    /// [`Rules`] (`Rules::Iso` vs `Rules::Pdfium`) across device defaults, `/OutputIntents`, CIE
    /// spaces, `Separation /All`, `DeviceN /None`, and `Type 4` PostScript tint transforms.
    #[must_use]
    pub fn eval_with_rules(&self, components: &[f32], rules: Rules) -> Option<Paint> {
        self.eval_inner(components, Some(rules))
    }

    fn eval_inner(&self, components: &[f32], rules_override: Option<Rules>) -> Option<Paint> {
        let need = self.components as usize;
        if components.len() < need {
            return None;
        }
        let c = &components[..need];
        match &self.kind {
            PreparedKind::DeviceGray => {
                let g = clamp01(c[0]);
                Some(Paint::Srgb([g, g, g]))
            }
            PreparedKind::DeviceRGB => {
                Some(Paint::Srgb([clamp01(c[0]), clamp01(c[1]), clamp01(c[2])]))
            }
            PreparedKind::DeviceCMYK { rules } => {
                let active = rules_override.unwrap_or(*rules);
                let (cy, mg, yl, bk) = (clamp01(c[0]), clamp01(c[1]), clamp01(c[2]), clamp01(c[3]));
                let rgb = match active {
                    Rules::Iso => [
                        1.0 - (cy + bk).min(1.0),
                        1.0 - (mg + bk).min(1.0),
                        1.0 - (yl + bk).min(1.0),
                    ],
                    _ => pdfium_cmyk_to_srgb(cy, mg, yl, bk),
                };
                Some(Paint::Srgb(rgb))
            }
            PreparedKind::Defaulted {
                rules,
                target,
                unprofiled,
            } => {
                let active = rules_override.unwrap_or(*rules);
                if active == Rules::Iso {
                    target.eval_inner(c, rules_override)
                } else {
                    unprofiled.eval_inner(c, rules_override)
                }
            }
            PreparedKind::CalGray {
                rules,
                white,
                gamma,
            } => {
                let active = rules_override.unwrap_or(*rules);
                let a = clamp01(c[0]);
                let rgb = match active {
                    Rules::Iso => {
                        let ag = a.powf(*gamma);
                        let xyz = [white[0] * ag, white[1] * ag, white[2] * ag];
                        let d65 = adapt_bradford(xyz, *white);
                        xyz_d65_to_srgb(d65)
                    }
                    _ => [a, a, a],
                };
                Some(Paint::Srgb(rgb))
            }
            PreparedKind::CalRGB {
                white,
                gamma,
                matrix,
            } => {
                let ar = clamp01(c[0]).powf(gamma[0]);
                let bg = clamp01(c[1]).powf(gamma[1]);
                let cb = clamp01(c[2]).powf(gamma[2]);
                let xyz = [
                    matrix[0] * ar + matrix[3] * bg + matrix[6] * cb,
                    matrix[1] * ar + matrix[4] * bg + matrix[7] * cb,
                    matrix[2] * ar + matrix[5] * bg + matrix[8] * cb,
                ];
                let d65 = adapt_bradford(xyz, *white);
                Some(Paint::Srgb(xyz_d65_to_srgb(d65)))
            }
            PreparedKind::Lab {
                rules,
                white,
                range,
            } => {
                let active = rules_override.unwrap_or(*rules);
                let l_star = clamp_pair(c[0], 0.0, 100.0);
                let a_star = clamp_pair(c[1], range[0], range[1]);
                let b_star = clamp_pair(c[2], range[2], range[3]);
                let m = (l_star + 16.0) / 116.0;
                let l = m + a_star / 500.0;
                let n = m - b_star / 200.0;
                let inv_f = |t: f32| -> f32 {
                    const DELTA: f32 = 6.0 / 29.0;
                    if t >= DELTA {
                        t * t * t
                    } else {
                        (108.0 / 841.0) * (t - 4.0 / 29.0)
                    }
                };
                let d65 = match active {
                    Rules::Iso => {
                        let xyz = [
                            white[0] * inv_f(l),
                            white[1] * inv_f(m),
                            white[2] * inv_f(n),
                        ];
                        adapt_bradford(xyz, *white)
                    }
                    _ => {
                        // PDFium (`CPDF_LabCS::GetRGB`, as of chromium/8152) ignores `/WhitePoint`
                        // and evaluates `Lab -> XYZ` with fixed constants `(0.957, 1.0, 1.0889)`.
                        const PDFIUM_LAB_WHITE: [f32; 3] = [0.957, 1.0, 1.0889];
                        [
                            PDFIUM_LAB_WHITE[0] * inv_f(l),
                            PDFIUM_LAB_WHITE[1] * inv_f(m),
                            PDFIUM_LAB_WHITE[2] * inv_f(n),
                        ]
                    }
                };
                Some(Paint::Srgb(xyz_d65_to_srgb(d65)))
            }
            #[cfg(feature = "icc")]
            PreparedKind::Icc {
                n,
                is_lab_pcs_input,
                only_iso,
                rules,
                range,
                transform,
                fallback,
            } => {
                let active = rules_override.unwrap_or(*rules);
                if *only_iso && active != Rules::Iso {
                    return fallback.eval_inner(c, rules_override);
                }
                let mut src = [0.0_f32; 4];
                normalize_icc_input(c, *n, *is_lab_pcs_input, range, &mut src);
                let mut dst = [0.0_f32; 3];
                if moxcms::TransformExecutor::transform(
                    transform.as_ref(),
                    &src[..*n as usize],
                    &mut dst,
                )
                .is_ok()
                {
                    Some(Paint::Srgb([
                        clamp01(dst[0]),
                        clamp01(dst[1]),
                        clamp01(dst[2]),
                    ]))
                } else {
                    fallback.eval_inner(c, rules_override)
                }
            }
            PreparedKind::IccFallback { fallback } => fallback.eval_inner(c, rules_override),
            PreparedKind::Indexed {
                hival,
                base_ranges,
                table,
                base,
            } => {
                let raw_idx = if c[0].is_finite() { c[0].round() } else { 0.0 };
                let idx = (raw_idx.clamp(0.0, f32::from(*hival)) as usize).min(*hival as usize);
                let m = base.components() as usize;
                let offset = idx * m;
                let mut mapped = [0.0_f32; 32];
                let mut mapped_vec = Vec::new();
                let dst: &mut [f32] = if m <= mapped.len() {
                    &mut mapped[..m]
                } else {
                    mapped_vec.resize(m, 0.0);
                    &mut mapped_vec
                };
                for (j, slot) in dst.iter_mut().enumerate() {
                    let byte = table.get(offset + j).copied().unwrap_or(0);
                    let t = f32::from(byte) / 255.0;
                    let (lo, hi) = base_ranges.get(j).copied().unwrap_or((0.0, 1.0));
                    *slot = lo + t * (hi - lo);
                }
                base.eval_inner(dst, rules_override)
            }
            PreparedKind::SeparationNone => Some(Paint::None),
            PreparedKind::SeparationAll {
                rules,
                tint_fallback,
            } => {
                let active = rules_override.unwrap_or(*rules);
                if active == Rules::Iso {
                    let g = 1.0 - clamp01(c[0]);
                    Some(Paint::Srgb([g, g, g]))
                } else if let Some((tint, alternate)) = tint_fallback {
                    eval_tint_transform(c, tint, alternate, rules_override)
                } else {
                    let g = 1.0 - clamp01(c[0]);
                    Some(Paint::Srgb([g, g, g]))
                }
            }
            PreparedKind::Tint {
                rules,
                all_none,
                tint,
                alternate,
            } => {
                let active = rules_override.unwrap_or(*rules);
                if *all_none && active == Rules::Iso {
                    return Some(Paint::None);
                }
                eval_tint_transform(c, tint, alternate, rules_override)
            }
        }
    }

    /// Evaluates `components` directly to normalized sRGB (`[f32; 3]`), returning `None` if
    /// evaluation fails or produces [`Paint::None`].
    #[must_use]
    pub fn eval_srgb(&self, components: &[f32]) -> Option<[f32; 3]> {
        self.eval(components)?.srgb()
    }

    /// Evaluates `components` directly to quantized `sRGB8` (`[u8; 3]`), returning `None` if
    /// evaluation fails or produces [`Paint::None`].
    #[must_use]
    pub fn eval_srgb8(&self, components: &[f32]) -> Option<[u8; 3]> {
        self.eval(components)?.srgb8()
    }

    /// Batch-converts `out.len()` packed pixel component tuples from `samples`
    /// (`samples.len() >= out.len() * self.components()`) into `sRGB8`, filling `backdrop` for
    /// [`Paint::None`] pixels.
    ///
    /// Returns `false` if `samples` is too short or any pixel fails to evaluate.
    #[must_use]
    pub fn eval_pixels_srgb8(
        &self,
        samples: &[f32],
        out: &mut [[u8; 3]],
        backdrop: [u8; 3],
    ) -> bool {
        self.eval_pixels_srgb8_inner(samples, out, backdrop, None)
    }

    /// Like [`Self::eval_pixels_srgb8`], overriding the active [`Rules`] across all nested/default
    /// spaces.
    #[must_use]
    pub fn eval_pixels_srgb8_with_rules(
        &self,
        samples: &[f32],
        out: &mut [[u8; 3]],
        backdrop: [u8; 3],
        rules: Rules,
    ) -> bool {
        self.eval_pixels_srgb8_inner(samples, out, backdrop, Some(rules))
    }

    fn eval_pixels_srgb8_inner(
        &self,
        samples: &[f32],
        out: &mut [[u8; 3]],
        backdrop: [u8; 3],
        rules_override: Option<Rules>,
    ) -> bool {
        let stride = self.components as usize;
        let Some(needed) = out.len().checked_mul(stride) else {
            return false;
        };
        if samples.len() < needed {
            return false;
        }
        if out.is_empty() {
            return true;
        }

        match &self.kind {
            PreparedKind::DeviceGray => {
                for (dst, &s) in out.iter_mut().zip(&samples[..needed]) {
                    let g = quantize_u8(s);
                    *dst = [g, g, g];
                }
                return true;
            }
            PreparedKind::DeviceRGB => {
                let triples = samples[..needed].as_chunks::<3>().0;
                for (dst, &[r, g, b]) in out.iter_mut().zip(triples) {
                    *dst = [quantize_u8(r), quantize_u8(g), quantize_u8(b)];
                }
                return true;
            }
            PreparedKind::DeviceCMYK { rules } => {
                let quads = samples[..needed].as_chunks::<4>().0;
                if rules_override.unwrap_or(*rules) == Rules::Iso {
                    for (dst, &[c, m, y, k]) in out.iter_mut().zip(quads) {
                        let (cy, mg, yl, bk) = (clamp01(c), clamp01(m), clamp01(y), clamp01(k));
                        *dst = quantize_srgb8([
                            1.0 - (cy + bk).min(1.0),
                            1.0 - (mg + bk).min(1.0),
                            1.0 - (yl + bk).min(1.0),
                        ]);
                    }
                } else {
                    for (dst, &[c, m, y, k]) in out.iter_mut().zip(quads) {
                        *dst = quantize_srgb8(pdfium_cmyk_to_srgb(
                            clamp01(c),
                            clamp01(m),
                            clamp01(y),
                            clamp01(k),
                        ));
                    }
                }
                return true;
            }
            PreparedKind::Defaulted {
                rules,
                target,
                unprofiled,
            } => {
                if rules_override.unwrap_or(*rules) == Rules::Iso {
                    return target.eval_pixels_srgb8_inner(samples, out, backdrop, rules_override);
                }
                return unprofiled.eval_pixels_srgb8_inner(samples, out, backdrop, rules_override);
            }
            PreparedKind::IccFallback { fallback } => {
                return fallback.eval_pixels_srgb8_inner(samples, out, backdrop, rules_override);
            }
            PreparedKind::SeparationNone => {
                out.fill(backdrop);
                return true;
            }
            #[cfg(feature = "icc")]
            PreparedKind::Icc {
                n,
                is_lab_pcs_input,
                only_iso,
                rules,
                range,
                transform,
                fallback,
            } => {
                if *only_iso && rules_override.unwrap_or(*rules) != Rules::Iso {
                    return fallback.eval_pixels_srgb8_inner(
                        samples,
                        out,
                        backdrop,
                        rules_override,
                    );
                }
                let ch = *n as usize;
                let mut src_chunk = [0.0_f32; 64 * 4];
                let mut dst_chunk = [0.0_f32; 64 * 3];
                let mut pixel_idx = 0_usize;
                while pixel_idx < out.len() {
                    let count = (out.len() - pixel_idx).min(64);
                    for k in 0..count {
                        let c_off = (pixel_idx + k) * ch;
                        normalize_icc_input(
                            &samples[c_off..c_off + ch],
                            *n,
                            *is_lab_pcs_input,
                            range,
                            &mut src_chunk[k * ch..(k + 1) * ch],
                        );
                    }
                    if moxcms::TransformExecutor::transform(
                        transform.as_ref(),
                        &src_chunk[..count * ch],
                        &mut dst_chunk[..count * 3],
                    )
                    .is_ok()
                    {
                        for k in 0..count {
                            let d = &dst_chunk[k * 3..k * 3 + 3];
                            out[pixel_idx + k] =
                                [quantize_u8(d[0]), quantize_u8(d[1]), quantize_u8(d[2])];
                        }
                    } else if !fallback.eval_pixels_srgb8_inner(
                        &samples[pixel_idx * ch..(pixel_idx + count) * ch],
                        &mut out[pixel_idx..pixel_idx + count],
                        backdrop,
                        rules_override,
                    ) {
                        return false;
                    }
                    pixel_idx += count;
                }
                return true;
            }
            PreparedKind::Indexed { hival, .. } if out.len() >= 16 => {
                let mut lut: [Option<[u8; 3]>; 256] = [None; 256];
                let hi = *hival;
                for (dst, &raw) in out.iter_mut().zip(&samples[..needed]) {
                    let r = if raw.is_finite() { raw.round() } else { 0.0 };
                    let idx = (r.clamp(0.0, f32::from(hi)) as usize).min(hi as usize);
                    if let Some(rgb) = lut[idx] {
                        *dst = rgb;
                    } else {
                        let Some(paint) = self.eval_inner(&[idx as f32], rules_override) else {
                            return false;
                        };
                        let rgb = paint.srgb8_over(backdrop);
                        lut[idx] = Some(rgb);
                        *dst = rgb;
                    }
                }
                return true;
            }
            _ => {}
        }

        for (i, dst) in out.iter_mut().enumerate() {
            let start = i * stride;
            let Some(paint) = self.eval_inner(&samples[start..start + stride], rules_override)
            else {
                return false;
            };
            *dst = paint.srgb8_over(backdrop);
        }
        true
    }
}

fn eval_tint_transform(
    c: &[f32],
    tint: &Function,
    alternate: &PreparedSpace,
    rules_override: Option<Rules>,
) -> Option<Paint> {
    let alt_n = alternate.components() as usize;
    let func_n = (tint.outputs() as usize).max(alt_n);
    let mut buf = [0.0_f32; 16];
    let mut heap = Vec::new();
    let func_out: &mut [f32] = if func_n <= buf.len() {
        &mut buf[..func_n]
    } else {
        heap.resize(func_n, 0.0);
        &mut heap
    };
    if !tint.eval_with_rules(c, func_out, rules_override) {
        return None;
    }
    alternate.eval_inner(&func_out[..alt_n], rules_override)
}

#[cfg(feature = "icc")]
#[inline]
fn normalize_icc_input(
    c: &[f32],
    n: u32,
    is_lab_pcs_input: bool,
    range: &[(f32, f32)],
    src: &mut [f32],
) {
    if is_lab_pcs_input && n == 3 {
        let l = clamp_pair(c[0], range[0].0, range[0].1);
        let a = clamp_pair(c[1], range[1].0, range[1].1);
        let b = clamp_pair(c[2], range[2].0, range[2].1);
        src[0] = (l / 100.0).clamp(0.0, 1.0);
        src[1] = ((a + 128.0) / 255.0).clamp(0.0, 1.0);
        src[2] = ((b + 128.0) / 255.0).clamp(0.0, 1.0);
    } else {
        for (i, &(r0, r1)) in range.iter().enumerate() {
            let clamped = clamp_pair(c[i], r0, r1);
            let span = r1 - r0;
            src[i] = if span == 0.0 {
                0.0
            } else {
                let v = (clamped - r0) / span;
                if v.is_finite() {
                    v.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            };
        }
    }
}

fn unprofiled_device_space(n: u32, rules: Rules) -> PreparedSpace {
    let (family, components, kind) = match n {
        1 => (Family::DeviceGray, 1, PreparedKind::DeviceGray),
        3 => (Family::DeviceRGB, 3, PreparedKind::DeviceRGB),
        _ => (Family::DeviceCMYK, 4, PreparedKind::DeviceCMYK { rules }),
    };
    PreparedSpace {
        family,
        components,
        decode_ranges: Some(vec![(0.0, 1.0); components as usize]),
        kind,
    }
}

struct PrepCtx<'l, 'o, O, S: ?Sized> {
    objects: O,
    options: &'l EvalOptions<'o>,
    caps: Caps,
    budget: &'l mut Budget,
    sink: &'l mut S,
}

impl<'o, O, S> PrepCtx<'_, 'o, O, S>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    fn say(&mut self, id: Option<ObjectId>, at: Option<Span>, fault: Fault) {
        if self.sink.wants() {
            self.sink.fault(Place::new(id, at), fault);
        }
    }

    fn build(
        &mut self,
        space: &Space<'o>,
        depth: usize,
        allow_defaults: bool,
    ) -> Result<Option<PreparedSpace>, Unreadable> {
        if depth > self.caps.space_depth {
            return Ok(None);
        }
        match space {
            Space::DeviceGray => self.prepare_device(
                Family::DeviceGray,
                1,
                allow_defaults
                    .then_some(self.options.default_gray)
                    .flatten(),
                PreparedKind::DeviceGray,
                depth,
            ),
            Space::DeviceRGB => self.prepare_device(
                Family::DeviceRGB,
                3,
                allow_defaults.then_some(self.options.default_rgb).flatten(),
                PreparedKind::DeviceRGB,
                depth,
            ),
            Space::DeviceCMYK => self.prepare_device(
                Family::DeviceCMYK,
                4,
                allow_defaults
                    .then_some(self.options.default_cmyk)
                    .flatten(),
                PreparedKind::DeviceCMYK {
                    rules: self.options.rules,
                },
                depth,
            ),
            Space::CalGray(cie) => Ok(Some(self.prepare_cal_gray(cie)?)),
            Space::CalRGB(cie) => Ok(Some(self.prepare_cal_rgb(cie)?)),
            Space::Lab(cie) => Ok(Some(self.prepare_lab(cie)?)),
            Space::ICCBased(icc) => self.prepare_icc(icc, depth),
            Space::Indexed(idx) => self.prepare_indexed(idx, depth),
            Space::Separation(sep) => self.prepare_separation(sep, depth),
            Space::DeviceN(dn) => self.prepare_device_n(dn, depth),
            Space::Pattern(_) => Ok(None),
        }
    }

    fn prepare_device(
        &mut self,
        family: Family,
        components: u32,
        default_override: Option<&'o Object>,
        native_kind: PreparedKind,
        depth: usize,
    ) -> Result<Option<PreparedSpace>, Unreadable> {
        let decode_ranges = Some(vec![(0.0, 1.0); components as usize]);

        // 1. ISO 32000-2 §8.6.5.6 `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` substitution:
        //    any color space with matching component count other than `Lab`, `Indexed`, or
        //    `Pattern` may substitute for an unprofiled device space.
        if self.options.rules == Rules::Iso
            && let Some(def_obj) = default_override
            && let Some(def_space) =
                Space::read_under(self.objects, def_obj, self.caps, self.budget, self.sink)?
            && !matches!(
                def_space.family(),
                Family::Lab | Family::Indexed | Family::Pattern
            )
            && def_space.components() == Some(components)
            && let Some(target) = self.build(&def_space, depth + 1, false)?
        {
            let unprofiled = PreparedSpace {
                family,
                components,
                decode_ranges: decode_ranges.clone(),
                kind: native_kind,
            };
            return Ok(Some(PreparedSpace {
                family,
                components,
                decode_ranges,
                kind: PreparedKind::Defaulted {
                    rules: self.options.rules,
                    target: Box::new(target),
                    unprofiled: Box::new(unprofiled),
                },
            }));
        }

        // 2. ISO 32000-2 §14.11.5 `/OutputIntents` destination profile fallback when unprofiled.
        #[cfg(feature = "icc")]
        if self.options.rules == Rules::Iso
            && let Some(profile_bytes) = self.options.output_intent_profile
            && let Some((transform, is_lab)) =
                open_icc_transform(profile_bytes, components, self.budget.stream_bytes())
        {
            let fallback = PreparedSpace {
                family,
                components,
                decode_ranges: decode_ranges.clone(),
                kind: native_kind,
            };
            return Ok(Some(PreparedSpace {
                family,
                components,
                decode_ranges,
                kind: PreparedKind::Icc {
                    n: components,
                    is_lab_pcs_input: is_lab,
                    only_iso: true,
                    rules: self.options.rules,
                    range: vec![(0.0, 1.0); components as usize],
                    transform,
                    fallback: Box::new(fallback),
                },
            }));
        }

        Ok(Some(PreparedSpace {
            family,
            components,
            decode_ranges,
            kind: native_kind,
        }))
    }

    fn prepare_cal_gray(&mut self, cie: &Cie<'o>) -> Result<PreparedSpace, Unreadable> {
        let white = valid_white(cie.white_point);
        let gamma = cie
            .cal_gray_gamma(&self.objects, self.budget)?
            .unwrap_or(1.0);
        Ok(PreparedSpace {
            family: Family::CalGray,
            components: 1,
            decode_ranges: Some(vec![(0.0, 1.0)]),
            kind: PreparedKind::CalGray {
                rules: self.options.rules,
                white,
                gamma,
            },
        })
    }

    fn prepare_cal_rgb(&mut self, cie: &Cie<'o>) -> Result<PreparedSpace, Unreadable> {
        let white = valid_white(cie.white_point);
        let (gamma, matrix) = cie.cal_rgb_params(&self.objects, self.budget)?;
        Ok(PreparedSpace {
            family: Family::CalRGB,
            components: 3,
            decode_ranges: Some(vec![(0.0, 1.0); 3]),
            kind: PreparedKind::CalRGB {
                white,
                gamma,
                matrix,
            },
        })
    }

    fn prepare_lab(&mut self, cie: &Cie<'o>) -> Result<PreparedSpace, Unreadable> {
        let white = valid_white(cie.white_point);
        let r64 = cie.lab_range(self.objects, self.budget)?;
        let range = [r64[0] as f32, r64[1] as f32, r64[2] as f32, r64[3] as f32];
        Ok(PreparedSpace {
            family: Family::Lab,
            components: 3,
            decode_ranges: Some(vec![(0.0, 100.0), (r64[0], r64[1]), (r64[2], r64[3])]),
            kind: PreparedKind::Lab {
                rules: self.options.rules,
                white,
                range,
            },
        })
    }

    fn prepare_icc(
        &mut self,
        icc: &Icc<'o>,
        depth: usize,
    ) -> Result<Option<PreparedSpace>, Unreadable> {
        let Some(n) = icc.n else {
            return Ok(None);
        };
        let range64 = icc
            .range(self.objects, self.budget)?
            .unwrap_or_else(|| vec![(0.0, 1.0); n as usize]);

        // Build `/Alternate` or device fallback for `n`.
        let fallback = if let Some(alt) = &icc.alternate
            && alt.components() == Some(n)
            && let Some(prep) = self.build(alt, depth + 1, false)?
        {
            prep
        } else {
            unprofiled_device_space(n, self.options.rules)
        };

        #[cfg(feature = "icc")]
        if let Some(stream) = icc.stream {
            match decode_held(&self.objects, stream, icc.id, self.budget) {
                Ok(bytes) => {
                    let opened = open_icc_transform(&bytes, n, self.budget.stream_bytes());
                    // The profile is let go once its transform is made.
                    self.budget.release_memory(bytes.len());
                    match opened {
                        Some((transform, is_lab)) => {
                            let range_f32 =
                                range64.iter().map(|&(a, b)| (a as f32, b as f32)).collect();
                            return Ok(Some(PreparedSpace {
                                family: Family::ICCBased,
                                components: n,
                                decode_ranges: Some(range64),
                                kind: PreparedKind::Icc {
                                    n,
                                    is_lab_pcs_input: is_lab,
                                    only_iso: false,
                                    rules: self.options.rules,
                                    range: range_f32,
                                    transform,
                                    fallback: Box::new(fallback),
                                },
                            }));
                        }
                        None => self.say(icc.id, None, Fault::IccProfile),
                    }
                }
                Err(StreamDecodeErr::Limit | StreamDecodeErr::Corrupt) => {
                    self.say(icc.id, None, Fault::IccProfile);
                }
                Err(StreamDecodeErr::Unreadable(e)) => return Err(e),
            }
        }

        Ok(Some(PreparedSpace {
            family: Family::ICCBased,
            components: n,
            decode_ranges: Some(range64),
            kind: PreparedKind::IccFallback {
                fallback: Box::new(fallback),
            },
        }))
    }

    fn prepare_indexed(
        &mut self,
        idx: &Indexed<'o>,
        depth: usize,
    ) -> Result<Option<PreparedSpace>, Unreadable> {
        let (Some(base_space), Some(hival)) = (idx.base.as_deref(), idx.hival) else {
            return Ok(None);
        };
        if matches!(base_space.family(), Family::Indexed | Family::Pattern) {
            return Ok(None);
        }
        let Some(base) = self.build(base_space, depth + 1, true)? else {
            return Ok(None);
        };
        let lookup = idx.lookup.as_ref();
        let bytes = match lookup.map(|lookup| lookup.bytes_within(&self.objects, self.budget)) {
            None => return Ok(None),
            Some(bytes) => bytes,
        };
        let bytes = match bytes {
            Ok(Some(b)) if self.budget.charge_memory(b.len()).is_ok() => b,
            Ok(Some(_)) => return Ok(None),
            Ok(None) | Err(LookupError::Locked) => return Ok(None),
            Err(LookupError::Limit) => {
                let lookup_id = match &idx.lookup {
                    Some(crate::space::Lookup::Stream { id, .. }) => *id,
                    _ => None,
                };
                self.say(lookup_id, None, Fault::LookupLength);
                return Ok(None);
            }
            Err(LookupError::Unreadable(e)) if e.goes_without() => {
                let lookup_id = match &idx.lookup {
                    Some(crate::space::Lookup::Stream { id, .. }) => *id,
                    _ => None,
                };
                self.say(lookup_id, None, Fault::LookupLength);
                return Ok(None);
            }
            Err(LookupError::Unreadable(e)) => return Err(e),
        };
        let base_ranges = base
            .decode_ranges
            .as_ref()
            .map(|pairs| pairs.iter().map(|&(a, b)| (a as f32, b as f32)).collect())
            .unwrap_or_else(|| vec![(0.0, 1.0); base.components() as usize]);

        Ok(Some(PreparedSpace {
            family: Family::Indexed,
            components: 1,
            decode_ranges: None,
            kind: PreparedKind::Indexed {
                hival,
                base_ranges,
                table: bytes.into_owned(),
                base: Box::new(base),
            },
        }))
    }

    fn prepare_separation(
        &mut self,
        sep: &Separation<'o>,
        depth: usize,
    ) -> Result<Option<PreparedSpace>, Unreadable> {
        let colorant = sep.name.map(Colorant::of);
        if colorant == Some(Colorant::None) {
            return Ok(Some(PreparedSpace {
                family: Family::Separation,
                components: 1,
                decode_ranges: Some(vec![(0.0, 1.0)]),
                kind: PreparedKind::SeparationNone,
            }));
        }
        if colorant == Some(Colorant::All) && self.options.rules == Rules::Iso {
            // Prepare the optional tint transform quietly so `eval_with_rules(..., Rules::Pdfium)`
            // reproduces PDFium without requiring a second `PreparedSpace::prepare` pass.
            let tint_fallback = if let (Some(alt_space), Some(tint_obj)) =
                (sep.alternate.as_deref(), sep.tint)
                && let Some(alternate) = (PrepCtx {
                    objects: self.objects,
                    options: self.options,
                    caps: self.caps,
                    budget: &mut *self.budget,
                    sink: &mut (),
                })
                .build(alt_space, depth + 1, true)?
                && let Some(tint) = Function::read_at_under(
                    self.objects,
                    tint_obj,
                    None,
                    Rules::Pdfium,
                    self.caps,
                    self.budget,
                    &mut (),
                )?
                && tint.inputs() == 1
                && tint.outputs() >= alternate.components()
            {
                Some((tint, Box::new(alternate)))
            } else {
                None
            };
            return Ok(Some(PreparedSpace {
                family: Family::Separation,
                components: 1,
                decode_ranges: Some(vec![(0.0, 1.0)]),
                kind: PreparedKind::SeparationAll {
                    rules: self.options.rules,
                    tint_fallback,
                },
            }));
        }
        let (Some(alt_space), Some(tint_obj)) = (sep.alternate.as_deref(), sep.tint) else {
            return Ok(None);
        };
        let Some(alternate) = self.build(alt_space, depth + 1, true)? else {
            return Ok(None);
        };
        let Some(tint) = Function::read_at_under(
            self.objects,
            tint_obj,
            None,
            self.options.rules,
            self.caps,
            self.budget,
            self.sink,
        )?
        else {
            return Ok(None);
        };
        if tint.inputs() != 1 || tint.outputs() < alternate.components() {
            return Ok(None);
        }
        let kind = if colorant == Some(Colorant::All) {
            PreparedKind::SeparationAll {
                rules: self.options.rules,
                tint_fallback: Some((tint, Box::new(alternate))),
            }
        } else {
            PreparedKind::Tint {
                rules: self.options.rules,
                all_none: false,
                tint,
                alternate: Box::new(alternate),
            }
        };
        Ok(Some(PreparedSpace {
            family: Family::Separation,
            components: 1,
            decode_ranges: Some(vec![(0.0, 1.0)]),
            kind,
        }))
    }

    fn prepare_device_n(
        &mut self,
        dn: &DeviceN<'o>,
        depth: usize,
    ) -> Result<Option<PreparedSpace>, Unreadable> {
        let (Some(m), Some(alt_space), Some(tint_obj)) =
            (dn.components, dn.alternate.as_deref(), dn.tint)
        else {
            return Ok(None);
        };
        let Some(alternate) = self.build(alt_space, depth + 1, true)? else {
            return Ok(None);
        };
        let Some(tint) = Function::read_at_under(
            self.objects,
            tint_obj,
            None,
            self.options.rules,
            self.caps,
            self.budget,
            self.sink,
        )?
        else {
            return Ok(None);
        };
        if tint.inputs() != m || tint.outputs() < alternate.components() {
            return Ok(None);
        }
        let all_none = dn.names.len() == m as usize
            && dn
                .names
                .iter()
                .all(|n| n.map(Colorant::of) == Some(Colorant::None));
        Ok(Some(PreparedSpace {
            family: Family::DeviceN,
            components: m,
            decode_ranges: Some(vec![(0.0, 1.0); m as usize]),
            kind: PreparedKind::Tint {
                rules: self.options.rules,
                all_none,
                tint,
                alternate: Box::new(alternate),
            },
        }))
    }
}

#[cfg(feature = "icc")]
const ICC_MEMO_MAX_BYTES: usize = 64 * 1024;
#[cfg(feature = "icc")]
const ICC_MEMO_SLOTS: usize = 4;

#[cfg(feature = "icc")]
struct IccMemoEntry {
    n: u32,
    bytes: Vec<u8>,
    transform: Arc<moxcms::TransformF32Executor>,
    is_lab: bool,
}

#[cfg(feature = "icc")]
#[derive(Default)]
struct IccMemo {
    slots: [Option<IccMemoEntry>; ICC_MEMO_SLOTS],
    next: usize,
}

#[cfg(feature = "icc")]
fn icc_memo() -> &'static Mutex<IccMemo> {
    static MEMO: OnceLock<Mutex<IccMemo>> = OnceLock::new();
    MEMO.get_or_init(|| Mutex::new(IccMemo::default()))
}

#[cfg(feature = "icc")]
fn open_icc_transform(
    bytes: &[u8],
    n: u32,
    stream_bytes: usize,
) -> Option<(Arc<moxcms::TransformF32Executor>, bool)> {
    use moxcms::{ColorProfile, DataColorSpace, Layout, ParsingOptions, TransformOptions};

    if bytes.len() > stream_bytes {
        return None;
    }

    if bytes.len() <= ICC_MEMO_MAX_BYTES
        && let Ok(guard) = icc_memo().lock()
    {
        for entry in guard.slots.iter().flatten() {
            if entry.n == n && entry.bytes.as_slice() == bytes {
                return Some((Arc::clone(&entry.transform), entry.is_lab));
            }
        }
    }

    let parse_opts = ParsingOptions {
        max_profile_size: stream_bytes.saturating_add(1),
        ..ParsingOptions::default()
    };
    let profile = ColorProfile::new_from_slice_with_options(bytes, parse_opts).ok()?;
    let (src_layout, is_lab) = match (n, profile.color_space) {
        (1, DataColorSpace::Gray) => (Layout::Gray, false),
        (3, DataColorSpace::Lab) => (Layout::Rgb, true),
        (
            3,
            DataColorSpace::Rgb
            | DataColorSpace::Xyz
            | DataColorSpace::Yxy
            | DataColorSpace::YCbr
            | DataColorSpace::Luv
            | DataColorSpace::Hsv
            | DataColorSpace::Hls
            | DataColorSpace::Cmy
            | DataColorSpace::Color3,
        ) => (Layout::Rgb, false),
        (4, DataColorSpace::Cmyk | DataColorSpace::Color4) => (Layout::Rgba, false),
        _ => return None,
    };
    let dst = ColorProfile::new_srgb();
    let transform = profile
        .create_transform_f32(src_layout, &dst, Layout::Rgb, TransformOptions::default())
        .ok()?;

    if bytes.len() <= ICC_MEMO_MAX_BYTES
        && let Ok(mut guard) = icc_memo().lock()
    {
        let idx = guard.next % ICC_MEMO_SLOTS;
        guard.next = guard.next.wrapping_add(1);
        guard.slots[idx] = Some(IccMemoEntry {
            n,
            bytes: bytes.to_vec(),
            transform: Arc::clone(&transform),
            is_lab,
        });
    }

    Some((transform, is_lab))
}

fn valid_white(wp: Option<[f64; 3]>) -> [f32; 3] {
    match wp {
        Some([x, y, z]) if x > 0.0 && y > 0.0 && z > 0.0 => [x as f32, y as f32, z as f32],
        _ => D65_WHITE,
    }
}

#[inline]
fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn adapt_bradford(xyz: [f32; 3], src_w: [f32; 3]) -> [f32; 3] {
    if (src_w[0] - D65_WHITE[0]).abs() < 1e-3
        && (src_w[1] - D65_WHITE[1]).abs() < 1e-3
        && (src_w[2] - D65_WHITE[2]).abs() < 1e-3
    {
        return xyz;
    }
    let ma = |v: [f32; 3]| -> [f32; 3] {
        [
            0.8951 * v[0] + 0.2664 * v[1] - 0.1614 * v[2],
            -0.7502 * v[0] + 1.7135 * v[1] + 0.0367 * v[2],
            0.0389 * v[0] - 0.0685 * v[1] + 1.0296 * v[2],
        ]
    };
    let rs = ma(src_w);
    let rd = ma(D65_WHITE);
    if rs[0].abs() < 1e-6 || rs[1].abs() < 1e-6 || rs[2].abs() < 1e-6 {
        return xyz;
    }
    let c = ma(xyz);
    let adapted = [
        c[0] * (rd[0] / rs[0]),
        c[1] * (rd[1] / rs[1]),
        c[2] * (rd[2] / rs[2]),
    ];
    [
        0.986_992_9 * adapted[0] - 0.147_054_3 * adapted[1] + 0.159_962_7 * adapted[2],
        0.432_305_3 * adapted[0] + 0.518_360_3 * adapted[1] + 0.049_291_2 * adapted[2],
        -0.008_528_7 * adapted[0] + 0.040_042_8 * adapted[1] + 0.968_486_7 * adapted[2],
    ]
}

#[inline]
fn linear_to_srgb(c: f32) -> f32 {
    let c = clamp01(c);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn xyz_d65_to_srgb(xyz: [f32; 3]) -> [f32; 3] {
    let r = 3.240_454_2 * xyz[0] - 1.537_138_5 * xyz[1] - 0.498_531_4 * xyz[2];
    let g = -0.969_266 * xyz[0] + 1.876_010_8 * xyz[1] + 0.041_556 * xyz[2];
    let b = 0.055_643_4 * xyz[0] - 0.204_025_9 * xyz[1] + 1.057_225_2 * xyz[2];
    [linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b)]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::RenderingIntent;
    use pdf_objects::limits::Bounds;
    use pdf_objects::{Dict, Stream, Value, Why, WithStreams};

    #[test]
    fn debug_output_is_bounded_for_large_profiles_and_spaces() {
        let marker = b"ICC_PROFILE_MARKER_DO_NOT_DUMP";
        let mut profile = vec![b'A'; 65_536];
        profile[1024..1024 + marker.len()].copy_from_slice(marker);

        let options = EvalOptions {
            output_intent_profile: Some(&profile),
            ..EvalOptions::ISO
        };
        let options_dbg = format!("{options:?}");
        assert!(options_dbg.contains("Some(65536 bytes)"), "{options_dbg}");
        assert!(!options_dbg.contains("ICC_PROFILE_MARKER_DO_NOT_DUMP"));
        assert!(options_dbg.len() < 1024, "too long: {}", options_dbg.len());

        let none_dbg = format!("{:?}", EvalOptions::PDFIUM);
        assert!(
            none_dbg.contains("output_intent_profile: None"),
            "{none_dbg}"
        );

        let icc_stream = Object::new(Value::Stream(Box::new(Stream::new(
            {
                let mut dict = Dict::new();
                dict.set("N", 3_i64);
                dict
            },
            profile.clone(),
        ))));
        let icc_array = Object::from(vec![Object::name("ICCBased"), icc_stream]);
        let empty: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let objects = WithStreams::new(&empty, |_: ObjectId, _: usize| {
            Ok::<Vec<u8>, Unreadable>(Vec::new())
        });
        let space = Space::read(&empty, &icc_array, &mut Budget::default(), &mut ())
            .unwrap()
            .unwrap();
        let space_dbg = format!("{space:?}");
        assert!(!space_dbg.contains("ICC_PROFILE_MARKER_DO_NOT_DUMP"));
        assert!(space_dbg.len() < 1024, "too long: {}", space_dbg.len());

        let prepared = PreparedSpace::prepare(
            objects,
            &icc_array,
            &options,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap()
        .unwrap();
        let prepared_dbg = format!("{prepared:?}");
        assert!(prepared_dbg.len() < 512, "too long: {}", prepared_dbg.len());

        let mut fn_dict = Dict::new();
        fn_dict.set("FunctionType", 0_i64);
        fn_dict.set(
            "Domain",
            Object::from(vec![Object::from(0.0), Object::from(1.0)]),
        );
        fn_dict.set(
            "Range",
            Object::from(vec![Object::from(0.0), Object::from(1.0)]),
        );
        fn_dict.set("Size", Object::from(vec![Object::from(65_536_i64)]));
        fn_dict.set("BitsPerSample", 8_i64);
        let fn_stream = Object::new(Value::Stream(Box::new(Stream::new(
            fn_dict,
            profile.clone(),
        ))));
        let func = Function::read(
            objects,
            &fn_stream,
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap()
        .unwrap();
        let func_dbg = format!("{func:?}");
        assert!(!func_dbg.contains("ICC_PROFILE_MARKER_DO_NOT_DUMP"));
        assert!(func_dbg.len() < 1024, "too long: {}", func_dbg.len());

        let intent = RenderingIntent::from_name(&profile);
        let intent_dbg = format!("{intent:?}");
        assert!(!intent_dbg.contains("ICC_PROFILE_MARKER_DO_NOT_DUMP"));
        assert!(intent_dbg.len() < 256, "too long: {}", intent_dbg.len());
    }

    /// A stream in place, unfiltered, of `dict` and `data`.
    fn stream(dict: Dict, data: &[u8]) -> Object {
        Object::new(Value::Stream(Box::new(Stream::new(dict, data.to_vec()))))
    }

    /// A PostScript calculator function of one input and one output, its
    /// program `program`, read, and its faults.
    fn calculator(program: &str) -> (Option<Function>, Vec<Fault>) {
        let mut dict = Dict::new();
        dict.set("FunctionType", 4_i64);
        dict.set(
            "Domain",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        dict.set(
            "Range",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        let function = stream(dict, program.as_bytes());
        let empty: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let objects = WithStreams::new(&empty, |id: ObjectId, _: usize| {
            Err::<Vec<u8>, _>(Unreadable::new(id, Why::Damaged, "none"))
        });
        let mut faults = Vec::new();
        let mut budget = Budget::default();
        let read = Function::read(objects, &function, Rules::Iso, &mut budget, &mut faults);
        let faults = faults.into_iter().map(|(_, fault)| fault).collect();
        (read.unwrap(), faults)
    }

    /// A program of [`POSTSCRIPT_OPS`](crate::POSTSCRIPT_OPS) tokens loads,
    /// and one of one more doesn't, told; a stack of
    /// [`POSTSCRIPT_STACK`](crate::POSTSCRIPT_STACK) evaluates, and one of one
    /// more doesn't.
    #[test]
    fn a_calculator_stops_at_its_tokens_and_its_stack() {
        assert_eq!(
            (crate::POSTSCRIPT_OPS, crate::POSTSCRIPT_STACK),
            (4096, 100)
        );
        let (at, faults) = calculator(&format!("{{ {}}}", "abs ".repeat(4096)));
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(at.unwrap().eval_vec(&[0.5]), Some(vec![0.5]));
        let (past, faults) = calculator(&format!("{{ {}}}", "abs ".repeat(4097)));
        assert_eq!((past, faults), (None, vec![Fault::TooManyOps]));

        // The input and 99 copies: 100 on the stack at once.
        let full = format!("{{ {}{}}}", "dup ".repeat(99), "pop ".repeat(99));
        let (full, _) = calculator(&full);
        assert_eq!(full.unwrap().eval_vec(&[0.5]), Some(vec![0.5]));
        let over = format!("{{ {}{}}}", "dup ".repeat(100), "pop ".repeat(100));
        let (over, _) = calculator(&over);
        assert_eq!(over.unwrap().eval_vec(&[0.5]), None);
    }

    /// A sampled function of `size` samples of 8 bits, its data `data`.
    fn sampled(size: i64, data: &[u8]) -> Object {
        let mut dict = Dict::new();
        dict.set("FunctionType", 0_i64);
        dict.set(
            "Domain",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        dict.set(
            "Range",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        dict.set("Size", Object::from(vec![Object::from(size)]));
        dict.set("BitsPerSample", 8_i64);
        stream(dict, data)
    }

    /// A function's or an Indexed space's lookup's stream data that doesn't
    /// read for the file's damage, or through a filter the reader doesn't
    /// take, is gone without; for the reader's own reason, past its bounds
    /// or a cap, behind a password or not given, it's the error, never gone
    /// without.
    #[test]
    fn stream_data_is_gone_without_only_where_the_file_broke_it() {
        let objects = BTreeMap::from([
            (ObjectId::new(9, 0), sampled(2, &[0, 255])),
            (ObjectId::new(8, 0), stream(Dict::new(), &[0; 6])),
        ]);
        let indexed = Object::from(vec![
            Object::name("Indexed"),
            Object::name("DeviceRGB"),
            Object::from(1),
            Object::reference(8),
        ]);
        let all = [
            Why::Damaged,
            Why::Filter,
            Why::Bounds,
            Why::Capped,
            Why::Locked,
            Why::Source,
        ];
        for why in all {
            let file = WithStreams::new(&objects, move |id: ObjectId, _: usize| {
                Err::<Vec<u8>, _>(Unreadable::new(id, why, "it fails"))
            });
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let mut budget = Budget::default();
            let function = Object::reference(9);
            let read = Function::read(file, &function, Rules::Iso, &mut budget, &mut faults);
            let options = EvalOptions::ISO;
            let mut told: Vec<(Place, Fault)> = Vec::new();
            let mut budget = Budget::default();
            let space = PreparedSpace::prepare(file, &indexed, &options, &mut budget, &mut told);
            let faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
            let told: Vec<Fault> = told.into_iter().map(|(_, fault)| fault).collect();
            if matches!(why, Why::Damaged | Why::Filter) {
                let read = read.unwrap();
                assert_eq!(
                    (read, faults),
                    (None, vec![Fault::SampleDataLength]),
                    "{why:?}"
                );
                assert!(space.is_ok(), "{why:?}");
                // A lookup that's damaged is none, as an object that isn't
                // there; one through a filter not taken is told.
                let lookup = if why == Why::Filter {
                    vec![Fault::LookupLength]
                } else {
                    vec![]
                };
                assert_eq!(told, lookup, "{why:?}");
            } else {
                assert_eq!(read.map(|_| ()).unwrap_err().why, why);
                assert_eq!(space.map(|_| ()).unwrap_err().why, why);
            }
        }
    }

    /// A sampled function's stream decoded is charged to the call's memory
    /// while it's unpacked, and to its work, a unit each `WORK_BYTES`; its
    /// values kept, and what else it keeps, are charged to the memory as
    /// they're kept, the stream's bytes given back once they're unpacked.
    /// Past what's left for the stream and its values together, or past
    /// what one stream may come to, it doesn't load, told as too many
    /// samples, as past the cap on samples it was; past what's left for
    /// what it keeps besides, it's told as keeping too much.
    #[test]
    fn a_sampled_function_spends_memory_and_stops_where_it_runs_out() {
        let empty: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let objects = WithStreams::new(&empty, |id: ObjectId, _: usize| {
            Err::<Vec<u8>, _>(Unreadable::new(id, Why::Damaged, "none"))
        });
        let read = |function: &Object, bounds: Bounds| {
            let mut budget = bounds.budget();
            let mut faults = Vec::new();
            let read = Function::read(objects, function, Rules::Iso, &mut budget, &mut faults);
            let faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
            (read.unwrap(), faults, budget)
        };
        // Its 256 bytes and its 256 values of 4 bytes held at once, then the
        // values and what else it keeps.
        let function = sampled(256, &[7; 256]);
        let (read_whole, faults, spent) = read(&function, Bounds::DEFAULT);
        let kept = read_whole.as_ref().map_or(0, Function::kept);
        assert!(kept > 256 * 4 && kept < 256 + 256 * 4, "{kept}");
        assert_eq!((read_whole.is_some(), faults), (true, vec![]));
        assert_eq!((spent.memory_used(), spent.work_used()), (kept, 256 / 64));
        let held = 256 + 256 * 4;
        let fits = read(&function, Bounds::DEFAULT.with_memory(held));
        assert_eq!((fits.0.is_some(), fits.1), (true, vec![]));
        assert_eq!(fits.2.memory_used(), kept);
        let short = read(&function, Bounds::DEFAULT.with_memory(held - 1));
        assert_eq!(
            (short.0.is_some(), short.1, short.2.memory_used()),
            (false, vec![Fault::TooManySamples], 0)
        );
        // Its stream's decode is past what's left of the work.
        let short = read(&function, Bounds::DEFAULT.with_work(256 / 64 - 1));
        assert_eq!(
            (short.0.is_some(), short.1, short.2.memory_used()),
            (false, vec![Fault::TooManySamples], 0)
        );
        let past = read(&function, Bounds::DEFAULT.with_stream_bytes(255));
        assert_eq!(
            (past.0.is_some(), past.1, past.2.memory_used()),
            (false, vec![Fault::TooManySamples], 0)
        );
        // Of 16 samples, what it keeps besides its values is more than its
        // stream: short of that, it's told as keeping too much.
        let small = sampled(16, &[7; 16]);
        let kept = read(&small, Bounds::DEFAULT).0.map_or(0, |f| f.kept());
        assert!(kept > 16 + 16 * 4, "{kept}");
        let fits = read(&small, Bounds::DEFAULT.with_memory(kept));
        assert_eq!((fits.0.is_some(), fits.1), (true, vec![]));
        let short = read(&small, Bounds::DEFAULT.with_memory(kept - 1));
        assert_eq!(
            (short.0.is_some(), short.1),
            (false, vec![Fault::TooMuchKept])
        );
    }

    /// A function's stream read again and again, as a shading painted again
    /// reads its function, holds no more of the call's memory each time:
    /// only what each function read keeps stays charged.
    #[test]
    fn a_functions_stream_read_again_holds_no_more_each_time() {
        let empty: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let objects = WithStreams::new(&empty, |id: ObjectId, _: usize| {
            Err::<Vec<u8>, _>(Unreadable::new(id, Why::Damaged, "none"))
        });
        let mut dict = Dict::new();
        dict.set("FunctionType", 4_i64);
        dict.set(
            "Domain",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        dict.set(
            "Range",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        let text = format!("{{ {} }}", " ".repeat(64 << 10));
        let program = stream(dict, text.as_bytes());
        let sampled = sampled(256, &[7; 256]);
        for (function, bytes) in [(&program, text.len()), (&sampled, 256)] {
            let mut alone = Budget::default();
            let kept = Function::read(objects, function, Rules::Iso, &mut alone, &mut ())
                .unwrap()
                .map_or(0, |f| f.kept());
            assert_eq!(alone.memory_used(), kept);
            // Room for the stream once and what's kept sixteen times: less
            // than the stream held sixteen times.
            let room = bytes + 16 * kept;
            assert!(room < 16 * (bytes + kept));
            let mut budget = Bounds::DEFAULT.with_memory(room).budget();
            for n in 0..16 {
                let read = Function::read(objects, function, Rules::Iso, &mut budget, &mut ());
                assert!(read.unwrap().is_some(), "{n}");
            }
            assert_eq!(budget.memory_used(), 16 * kept);
        }
    }

    /// A stitching function of one input, whose subfunctions are `kids`.
    fn stitching_of(kids: Vec<Object>) -> Object {
        let k = kids.len();
        let mut dict = Dict::new();
        dict.set("FunctionType", 3_i64);
        dict.set(
            "Domain",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        dict.set("Functions", Object::from(kids));
        let bounds = (1..k).map(|i| Object::from(i as f64 / k as f64));
        dict.set("Bounds", Object::from(bounds.collect::<Vec<_>>()));
        let encode = (0..k).flat_map(|_| [Object::from(0), Object::from(1)]);
        dict.set("Encode", Object::from(encode.collect::<Vec<_>>()));
        Object::from(dict)
    }

    /// Each function read is charged what it keeps of its own to the call's
    /// memory: one that fits keeps what's charged, and one that names a
    /// subfunction twice at each of thirty levels, 2^30 copies kept once for
    /// each, stops where the memory runs out, told once, long before its
    /// work does, read alone or as a DeviceN space's tint.
    #[test]
    fn a_functions_parts_spend_memory_and_stop_where_it_runs_out() {
        // Object 1 a Type 2 function, and each above it a stitching function
        // naming the one below twice: object n holds 2^(n - 1) copies of 1.
        let mut store: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let mut leaf = Dict::new();
        leaf.set("FunctionType", 2_i64);
        leaf.set(
            "Domain",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        leaf.set("N", 1_i64);
        store.insert(ObjectId::new(1, 0), Object::from(leaf));
        for n in 2..=31 {
            let kids = vec![Object::reference(n - 1); 2];
            store.insert(ObjectId::new(n, 0), stitching_of(kids));
        }
        let objects = WithStreams::new(&store, |id: ObjectId, _: usize| {
            Err::<Vec<u8>, _>(Unreadable::new(id, Why::Damaged, "none"))
        });
        let read = |at: u32, bounds: Bounds| {
            let mut budget = bounds.budget();
            let mut faults = Vec::new();
            let function = Object::reference(at);
            let read = Function::read(objects, &function, Rules::Iso, &mut budget, &mut faults);
            let faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
            (read.unwrap(), faults, budget)
        };

        // Three levels: fifteen functions, each looked up once, and each
        // charged what it keeps, nothing else.
        let (whole, faults, spent) = read(4, Bounds::DEFAULT);
        let kept = whole.as_ref().map_or(0, Function::kept);
        assert_eq!((whole.is_some(), faults), (true, vec![]));
        assert_eq!((spent.work_used(), spent.memory_used()), (15, kept));
        let fits = read(4, Bounds::DEFAULT.with_memory(kept));
        assert_eq!((fits.0, fits.1), (whole, vec![]));
        let short = read(4, Bounds::DEFAULT.with_memory(kept - 1));
        assert_eq!((short.0, short.1), (None, vec![Fault::TooMuchKept]));

        // What one keeps counts its arrays: a Type 2 function of 1,000
        // outputs keeps its domain's pair and its /C0 and /C1, 4 bytes an
        // element, beside itself.
        let mut wide = Dict::new();
        wide.set("FunctionType", 2_i64);
        wide.set(
            "Domain",
            Object::from(vec![Object::from(0), Object::from(1)]),
        );
        wide.set("C0", Object::from(vec![Object::from(0); 1000]));
        wide.set("C1", Object::from(vec![Object::from(1); 1000]));
        wide.set("N", 1_i64);
        let mut budget = Budget::default();
        let wide = Function::read(
            objects,
            &Object::from(wide),
            Rules::Iso,
            &mut budget,
            &mut (),
        );
        assert_eq!(wide.unwrap().map(|f| f.outputs()), Some(1000));
        let arrays = size_of::<(f32, f32)>() + 2 * 1000 * size_of::<f32>();
        assert_eq!(budget.memory_used(), size_of::<Function>() + arrays);

        // Thirty levels, under 64 KiB and a million lookups: the memory runs
        // out, told once, each function on the way up not loading.
        let small = Bounds::DEFAULT.with_memory(64 << 10).with_work(1 << 20);
        let (deep, faults, spent) = read(31, small);
        assert_eq!(deep, None);
        let told = |fault| faults.iter().filter(|&&told| told == fault).count();
        assert_eq!(
            (told(Fault::TooMuchKept), told(Fault::TooManyVisits)),
            (1, 0)
        );
        assert!(spent.memory_used() <= 64 << 10);
        let built = (64 << 10) / size_of::<Function>();
        assert!(spent.work_used() <= (built + 31) as u64, "{spent:?}");

        // As a DeviceN space's tint, prepared, the same.
        let space = Object::from(vec![
            Object::name("DeviceN"),
            Object::from(vec![Object::name("Spot")]),
            Object::name("DeviceGray"),
            Object::reference(31),
        ]);
        let mut budget = small.budget();
        let prepared =
            PreparedSpace::prepare(objects, &space, &EvalOptions::ISO, &mut budget, &mut ());
        assert!(prepared.unwrap().is_none());
        assert!(budget.work_used() <= (built + 31) as u64, "{budget:?}");
        let mut budget = Budget::default();
        let space = Object::from(vec![
            Object::name("DeviceN"),
            Object::from(vec![Object::name("Spot")]),
            Object::name("DeviceGray"),
            Object::reference(4),
        ]);
        let prepared =
            PreparedSpace::prepare(objects, &space, &EvalOptions::ISO, &mut budget, &mut ());
        assert_eq!(prepared.unwrap().map(|p| p.components()), Some(1));
    }

    /// An `ICCBased` space's profile is charged to the call's memory while
    /// its transform is made, and given back then, and to its work, a unit
    /// each `WORK_BYTES`: so a space prepared again and again, as a render
    /// paints it, holds no more of the memory each time, and is drawn
    /// through its profile each time under room for the profile once.
    #[cfg(feature = "icc")]
    #[test]
    fn an_icc_profile_is_given_back_once_its_transform_is_made() {
        let mut profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        profile.resize(64 << 10, 0);
        let mut store: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let mut dict = Dict::new();
        dict.set("N", 3_i64);
        dict.set("Alternate", Object::name("DeviceRGB"));
        store.insert(ObjectId::new(1, 0), stream(dict, &profile));
        let icc = Object::from(vec![Object::name("ICCBased"), Object::reference(1)]);
        let objects = WithStreams::new(&store, |id: ObjectId, limit: usize| {
            let bytes = store[&id].as_stream().unwrap().data.bytes().unwrap();
            if bytes.len() > limit {
                return Err(Unreadable::new(id, Why::Limit, "past limit"));
            }
            Ok(bytes.to_vec())
        });
        let green = [0.2, 0.6, 0.3];
        let painted = |budget: &mut Budget| {
            let mut faults = Vec::new();
            let prepared =
                PreparedSpace::prepare(objects, &icc, &EvalOptions::ISO, budget, &mut faults);
            let rgb = prepared.unwrap().unwrap().eval_srgb8(&green);
            let faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
            (rgb, faults)
        };
        let device = Object::name("DeviceRGB");
        let mut budget = Budget::default();
        let alternate =
            PreparedSpace::prepare(objects, &device, &EvalOptions::ISO, &mut budget, &mut ());
        let alternate = alternate.unwrap().unwrap().eval_srgb8(&green);
        // Through the profile, not its alternate.
        let (profiled, faults) = painted(&mut Budget::default());
        assert_eq!(faults, vec![]);
        assert_ne!(profiled, alternate);
        let mut budget = Bounds::DEFAULT.with_memory(profile.len()).budget();
        for n in 0..16 {
            assert_eq!(painted(&mut budget), (profiled, vec![]), "{n}");
        }
        assert_eq!(budget.memory_used(), 0);
        // A unit each looking its stream up, and one each 64 bytes of it.
        assert_eq!(
            budget.work_used(),
            16 * (1 + (64 << 10) / pdf_objects::limits::WORK_BYTES)
        );
        // Without room for it held, it's drawn through its alternate, told.
        let mut short = Bounds::DEFAULT.with_memory(profile.len() - 1).budget();
        assert_eq!(painted(&mut short), (alternate, vec![Fault::IccProfile]));
    }

    /// An `ICCBased` space whose `/Alternate` is past the depth, a level down
    /// at 0 and behind `/DefaultRGB` at 1, falls back to its device space.
    #[test]
    fn an_icc_space_at_the_depth_falls_back_to_its_device_space() {
        let mut store: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let mut dict = Dict::new();
        dict.set("N", 3_i64);
        dict.set("Alternate", Object::name("DeviceRGB"));
        store.insert(
            ObjectId::new(1, 0),
            stream(dict, b"not-a-valid-icc-profile"),
        );
        let icc_root = Object::from(vec![Object::name("ICCBased"), Object::reference(1)]);
        let objects = WithStreams::new(&store, |id: ObjectId, limit: usize| {
            let bytes = store[&id].as_stream().unwrap().data.bytes().unwrap();
            if bytes.len() > limit {
                return Err(Unreadable::new(id, Why::Limit, "past limit"));
            }
            Ok(bytes.to_vec())
        });
        let depth = |space_depth| Caps {
            space_depth,
            ..Caps::DEFAULT
        };
        let prepare = |value: &Object, options: &EvalOptions, caps: Caps| {
            let mut budget = Budget::default();
            PreparedSpace::prepare_under(objects, value, options, caps, &mut budget, &mut ())
                .unwrap()
                .unwrap()
        };
        let zero = prepare(&icc_root, &EvalOptions::ISO, depth(0));
        assert_eq!(zero.eval_srgb8(&[1.0, 0.0, 0.0]), Some([255, 0, 0]));
        let mut defaulted = EvalOptions::ISO;
        defaulted.default_rgb = Some(&icc_root);
        let one = prepare(&Object::name("DeviceRGB"), &defaulted, depth(1));
        assert_eq!(one.eval_srgb8(&[1.0, 0.0, 0.0]), Some([255, 0, 0]));
    }
}
