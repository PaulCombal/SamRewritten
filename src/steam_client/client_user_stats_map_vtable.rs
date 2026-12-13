// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Paul <abonnementspaul (at) gmail.com>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

// Per-app dispatcher for IClientUserStats. Every method takes the app it
// acts on, which is how one instance serves any app id without the process
// being registered as running it.
//
// Valve reorders and re-signs this interface without notice, and the stable and
// beta clients can disagree: the Nov 2026 beta inserted a slot and switched
// `CGameID const&` to an app id by value while stable kept both. Each method is
// found by the name its stub embeds, and the widths the stub serialises must
// match one of the two known signatures exactly, which also tells which game
// argument it takes. Either one travels in a single integer register, so one
// fn type covers both.

use crate::dev_println;
use crate::steam_client::steamworks_types::{AppId_t, CGameID, CSteamID, SteamAPICall_t};
use crate::steam_client::vtable_probe::{ArgShape, arg_shape, find_slot_by_name, slot_is_named};
use std::os::raw::{c_char, c_void};

#[repr(C)]
pub struct IClientUserStatsMap {
    pub vtable: *const *const c_void,
}

type This = *mut IClientUserStatsMap;

/// An `AppId_t` or a `*const CGameID`, see [`GameArgKind`].
pub type GameArg = usize;

#[derive(Clone, Copy, Debug)]
pub enum GameArgKind {
    AppId,
    GameIdRef,
}

impl GameArgKind {
    /// `game_id` must outlive the call the result is passed to.
    pub fn encode(self, app_id: AppId_t, game_id: &CGameID) -> GameArg {
        match self {
            GameArgKind::AppId => app_id as GameArg,
            GameArgKind::GameIdRef => game_id as *const CGameID as GameArg,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Bound<F> {
    pub call: F,
    pub game_arg: GameArgKind,
}

pub struct ClientUserStatsMapMethods {
    pub get_num_achievements: Option<Bound<unsafe extern "C" fn(This, GameArg) -> u32>>,
    /// Older clients read only a byte of the trailing argument; both get 0.
    pub request_current_stats: Option<Bound<unsafe extern "C" fn(This, GameArg, u32) -> bool>>,
    pub get_stat_i32:
        Option<Bound<unsafe extern "C" fn(This, GameArg, *const c_char, *mut i32) -> bool>>,
    pub get_stat_f32:
        Option<Bound<unsafe extern "C" fn(This, GameArg, *const c_char, *mut f32) -> bool>>,
    pub set_stat_i32:
        Option<Bound<unsafe extern "C" fn(This, GameArg, *const c_char, i32) -> bool>>,
    pub set_stat_f32:
        Option<Bound<unsafe extern "C" fn(This, GameArg, *const c_char, f32) -> bool>>,
    pub get_achievement: Option<
        Bound<unsafe extern "C" fn(This, GameArg, *const c_char, *mut bool, *mut u32) -> bool>,
    >,
    pub set_achievement: Option<Bound<unsafe extern "C" fn(This, GameArg, *const c_char) -> bool>>,
    pub clear_achievement:
        Option<Bound<unsafe extern "C" fn(This, GameArg, *const c_char) -> bool>>,
    pub store_stats: Option<Bound<unsafe extern "C" fn(This, GameArg) -> bool>>,
    pub request_user_stats:
        Option<Bound<unsafe extern "C" fn(This, CSteamID, GameArg) -> SteamAPICall_t>>,
    pub get_user_achievement: Option<
        Bound<
            unsafe extern "C" fn(
                This,
                CSteamID,
                GameArg,
                *const c_char,
                *mut bool,
                *mut u32,
            ) -> bool,
        >,
    >,
    pub reset_all_stats: Option<Bound<unsafe extern "C" fn(This, GameArg, bool) -> bool>>,
    pub get_num_achieved_achievements: Option<Bound<unsafe extern "C" fn(This, GameArg) -> u32>>,
    pub request_global_achievement_percentages:
        Option<Bound<unsafe extern "C" fn(This, GameArg) -> SteamAPICall_t>>,
    pub get_achievement_achieved_percent:
        Option<Bound<unsafe extern "C" fn(This, GameArg, *const c_char, *mut f32) -> bool>>,
}

const SLOT_SEARCH_RADIUS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overload {
    Unique,
    Int,
    Float,
}

struct Method {
    name: &'static str,
    overload: Overload,
    expected_slot: usize,
    /// Widths serialised after the game argument, with an app id / a game id.
    rest: (&'static [u32], &'static [u32]),
}

const fn method(name: &'static str, expected_slot: usize) -> Method {
    Method {
        name,
        overload: Overload::Unique,
        expected_slot,
        rest: (&[], &[]),
    }
}

const fn overload(name: &'static str, overload: Overload, expected_slot: usize) -> Method {
    Method {
        overload,
        ..method(name, expected_slot)
    }
}

const fn with_rest(m: Method, app_id: &'static [u32], game_id: &'static [u32]) -> Method {
    Method {
        rest: (app_id, game_id),
        ..m
    }
}

const GET_NUM_ACHIEVEMENTS: Method = method("GetNumAchievements", 3);
const REQUEST_CURRENT_STATS: Method = with_rest(method("RequestCurrentStats", 5), &[4], &[1]);
const GET_STAT_I32: Method = overload("GetStat", Overload::Int, 7);
const GET_STAT_F32: Method = overload("GetStat", Overload::Float, 8);
const SET_STAT_I32: Method = with_rest(overload("SetStat", Overload::Int, 9), &[4], &[4]);
const SET_STAT_F32: Method = with_rest(overload("SetStat", Overload::Float, 10), &[4], &[4]);
const GET_ACHIEVEMENT: Method = method("GetAchievement", 12);
const SET_ACHIEVEMENT: Method = method("SetAchievement", 13);
const CLEAR_ACHIEVEMENT: Method = method("ClearAchievement", 14);
const STORE_STATS: Method = method("StoreStats", 16);
const REQUEST_USER_STATS: Method = method("RequestUserStats", 23);
const GET_USER_ACHIEVEMENT: Method = method("GetUserAchievement", 26);
const RESET_ALL_STATS: Method = with_rest(method("ResetAllStats", 28), &[1], &[1]);
const GET_NUM_ACHIEVED_ACHIEVEMENTS: Method = method("GetNumAchievedAchievements", 41);
const REQUEST_GLOBAL_ACHIEVEMENT_PERCENTAGES: Method =
    method("RequestGlobalAchievementPercentages", 44);
const GET_ACHIEVEMENT_ACHIEVED_PERCENT: Method = method("GetAchievementAchievedPercent", 47);

impl Method {
    fn label(&self) -> String {
        match self.overload {
            Overload::Unique => self.name.to_owned(),
            Overload::Int => format!("{}(i32)", self.name),
            Overload::Float => format!("{}(f32)", self.name),
        }
    }

    /// Strings and a `CSteamID` leave no width, so they aren't compared.
    fn game_arg(&self, shape: &ArgShape) -> Option<GameArgKind> {
        let (&game, rest) = shape.widths.split_first()?;
        let (&4, rest) = rest.split_last()? else {
            return None;
        };
        // Newer stubs consult a cache before serialising, so an unrelated
        // pointer load may precede a by-value app id.
        match (game, shape.first_by_ref) {
            (4, _) if rest == self.rest.0 => Some(GameArgKind::AppId),
            (8, true) if rest == self.rest.1 => Some(GameArgKind::GameIdRef),
            _ => None,
        }
    }

    unsafe fn locate(&self, vtable: *const *const c_void) -> Option<usize> {
        let slot = unsafe {
            find_slot_by_name(vtable, self.expected_slot, SLOT_SEARCH_RADIUS, self.name)
        }?;
        if self.overload == Overload::Unique {
            return Some(slot);
        }
        let named =
            |s: Option<usize>| s.is_some_and(|s| unsafe { slot_is_named(vtable, s, self.name) });
        let first = match (named(slot.checked_sub(1)), named(slot.checked_add(1))) {
            (true, false) => slot - 1,
            (false, true) => slot,
            _ => return None,
        };
        // MSVC lays each overload group out in reverse declaration order.
        let int_first = cfg!(not(windows));
        Some(if (self.overload == Overload::Int) == int_first {
            first
        } else {
            first + 1
        })
    }
}

/// `F` must be the `unsafe extern "C" fn` type of the slot `ptr` came from.
unsafe fn as_fn_ptr<F: Copy>(ptr: *const c_void) -> F {
    const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
    unsafe { std::mem::transmute_copy::<*const c_void, F>(&ptr) }
}

impl ClientUserStatsMapMethods {
    /// A method that is gone or takes arguments we don't recognise is left
    /// out, so only the features that call it stop working.
    pub unsafe fn resolve(this: This) -> Self {
        let vtable = unsafe { (*this).vtable };
        let bind = |m: &Method| -> Option<(*const c_void, GameArgKind)> {
            let Some(slot) = (unsafe { m.locate(vtable) }) else {
                eprintln!(
                    "[STATS MAP] {} not found, this Steam client changed it; features using it are unavailable",
                    m.label()
                );
                return None;
            };
            let shape = unsafe { arg_shape(vtable, slot) };
            let game_arg = match shape.as_ref().and_then(|shape| m.game_arg(shape)) {
                Some(game_arg) => game_arg,
                None => {
                    eprintln!(
                        "[STATS MAP] {} has a signature this version doesn't know ({shape:?}); features using it are unavailable",
                        m.label()
                    );
                    return None;
                }
            };
            if slot != m.expected_slot {
                dev_println!(
                    "STATS MAP",
                    "{} at slot {slot} (expected {}), game argument {game_arg:?}",
                    m.label(),
                    m.expected_slot
                );
            }
            Some((unsafe { *vtable.add(slot) }, game_arg))
        };
        macro_rules! resolve {
            ($m:expr) => {
                bind(&$m).map(|(ptr, game_arg)| Bound {
                    call: unsafe { as_fn_ptr(ptr) },
                    game_arg,
                })
            };
        }
        Self {
            get_num_achievements: resolve!(GET_NUM_ACHIEVEMENTS),
            request_current_stats: resolve!(REQUEST_CURRENT_STATS),
            get_stat_i32: resolve!(GET_STAT_I32),
            get_stat_f32: resolve!(GET_STAT_F32),
            set_stat_i32: resolve!(SET_STAT_I32),
            set_stat_f32: resolve!(SET_STAT_F32),
            get_achievement: resolve!(GET_ACHIEVEMENT),
            set_achievement: resolve!(SET_ACHIEVEMENT),
            clear_achievement: resolve!(CLEAR_ACHIEVEMENT),
            store_stats: resolve!(STORE_STATS),
            request_user_stats: resolve!(REQUEST_USER_STATS),
            get_user_achievement: resolve!(GET_USER_ACHIEVEMENT),
            reset_all_stats: resolve!(RESET_ALL_STATS),
            get_num_achieved_achievements: resolve!(GET_NUM_ACHIEVED_ACHIEVEMENTS),
            request_global_achievement_percentages: resolve!(
                REQUEST_GLOBAL_ACHIEVEMENT_PERCENTAGES
            ),
            get_achievement_achieved_percent: resolve!(GET_ACHIEVEMENT_ACHIEVED_PERCENT),
        }
    }
}
