#![allow(clippy::clone_on_copy)]
#![allow(clippy::collapsible_else_if)]
#![allow(clippy::collapsible_if)]
#![allow(clippy::enum_variant_names)]
#![allow(clippy::for_kv_map)]
#![allow(clippy::get_first)]
#![allow(clippy::identity_op)]
#![allow(clippy::if_same_then_else)]
#![allow(clippy::len_without_is_empty)]
#![allow(clippy::manual_map)]
#![allow(clippy::manual_ok_err)]
#![allow(clippy::manual_range_contains)]
#![allow(clippy::match_like_matches_macro)]
#![allow(clippy::mem_replace_option_with_none)]
#![allow(clippy::missing_safety_doc)]
#![allow(clippy::module_inception)]
#![allow(clippy::needless_lifetimes)]
#![allow(clippy::new_without_default)]
#![allow(clippy::redundant_closure)]
#![allow(clippy::redundant_pattern_matching)]
#![allow(clippy::result_unit_err)]
#![allow(clippy::should_implement_trait)]
#![allow(clippy::single_char_add_str)]
#![allow(clippy::single_match)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]
#![allow(clippy::wrong_self_convention)]
#![deny(clippy::cast_lossless)]
#![deny(clippy::cast_possible_truncation)]
#![deny(clippy::cast_possible_wrap)]
#![deny(clippy::str_to_string)]
#![deny(clippy::uninlined_format_args)]
#![deny(unreachable_pub)]

pub(crate) mod anyhow_util;
pub(crate) mod context;
pub(crate) mod error;
pub(crate) mod format_stack;
pub(crate) mod macros;
pub(crate) mod result;

#[allow(unused_imports)]
pub(crate) use crate::arc_error::context::ArcErrorContext;
pub(crate) use crate::arc_error::error::ArcError;
pub(crate) use crate::arc_error::result::ArcResult;

#[allow(non_snake_case)]
#[inline]
#[expect(dead_code)]
pub(crate) fn Ok<T>(value: T) -> ArcResult<T> {
    Result::Ok(value)
}
