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
// Valve reorders and re-signs this interface without notice (Nov 2026 inserted
// a slot and switched `CGameID const&` to an app id by value), so each method is
// located by its stub hash rather than trusted at a fixed index. The hashes are
// identical on Linux and Windows; only the overload order differs, and the hash
// settles which half is which.

use crate::dev_println;
use crate::steam_client::steamworks_types::{AppId_t, CSteamID, SteamAPICall_t};
use crate::steam_client::vtable_probe::{StubHash, find_slot_by_hash};
use std::os::raw::{c_char, c_void};

#[repr(C)]
pub struct IClientUserStatsMap {
    pub vtable: *const *const c_void,
}

type This = *mut IClientUserStatsMap;

pub struct ClientUserStatsMapMethods {
    pub get_num_achievements: Option<unsafe extern "C" fn(This, AppId_t) -> u32>,
    pub request_current_stats: Option<unsafe extern "C" fn(This, AppId_t, u32) -> bool>,
    pub get_stat_i32: Option<unsafe extern "C" fn(This, AppId_t, *const c_char, *mut i32) -> bool>,
    pub get_stat_f32: Option<unsafe extern "C" fn(This, AppId_t, *const c_char, *mut f32) -> bool>,
    pub set_stat_i32: Option<unsafe extern "C" fn(This, AppId_t, *const c_char, i32) -> bool>,
    pub set_stat_f32: Option<unsafe extern "C" fn(This, AppId_t, *const c_char, f32) -> bool>,
    pub get_achievement:
        Option<unsafe extern "C" fn(This, AppId_t, *const c_char, *mut bool, *mut u32) -> bool>,
    pub set_achievement: Option<unsafe extern "C" fn(This, AppId_t, *const c_char) -> bool>,
    pub clear_achievement: Option<unsafe extern "C" fn(This, AppId_t, *const c_char) -> bool>,
    pub store_stats: Option<unsafe extern "C" fn(This, AppId_t) -> bool>,
    pub request_user_stats: Option<unsafe extern "C" fn(This, CSteamID, AppId_t) -> SteamAPICall_t>,
    pub get_user_achievement: Option<
        unsafe extern "C" fn(This, CSteamID, AppId_t, *const c_char, *mut bool, *mut u32) -> bool,
    >,
    pub reset_all_stats: Option<unsafe extern "C" fn(This, AppId_t, bool) -> bool>,
    pub get_num_achieved_achievements: Option<unsafe extern "C" fn(This, AppId_t) -> u32>,
    pub request_global_achievement_percentages:
        Option<unsafe extern "C" fn(This, AppId_t) -> SteamAPICall_t>,
    pub get_achievement_achieved_percent:
        Option<unsafe extern "C" fn(This, AppId_t, *const c_char, *mut f32) -> bool>,
}

const SLOT_SEARCH_RADIUS: usize = 16;

struct Method {
    name: &'static str,
    expected_slot: usize,
    hash: StubHash,
}

macro_rules! method {
    ($name:literal, $slot:literal, $h0:literal, $h1:literal) => {
        Method {
            name: $name,
            expected_slot: $slot,
            hash: StubHash($h0, $h1),
        }
    };
}

const GET_NUM_ACHIEVEMENTS: Method = method!("GetNumAchievements", 3, 0xba52364a, 0xbd1a3a0c);
const REQUEST_CURRENT_STATS: Method = method!("RequestCurrentStats", 5, 0x2770122a, 0x2a38d2ef);
const GET_STAT_I32: Method = method!("GetStat(i32)", 7, 0x8b4d6418, 0x8e17dde4);
const GET_STAT_F32: Method = method!("GetStat(f32)", 8, 0xc82b53e2, 0xcaf7c5b6);
const SET_STAT_I32: Method = method!("SetStat(i32)", 9, 0xf4097106, 0xf6d6dede);
const SET_STAT_F32: Method = method!("SetStat(f32)", 10, 0xb3459d53, 0xb6134a2c);
const GET_ACHIEVEMENT: Method = method!("GetAchievement", 12, 0x26ba179f, 0x298b7587);
const SET_ACHIEVEMENT: Method = method!("SetAchievement", 13, 0x9be6cf44, 0x9eb96831);
const CLEAR_ACHIEVEMENT: Method = method!("ClearAchievement", 14, 0x8c49199d, 0x8f1c308c);
const STORE_STATS: Method = method!("StoreStats", 16, 0x383f3621, 0x3b0d9ffd);
const REQUEST_USER_STATS: Method = method!("RequestUserStats", 23, 0x177f9cdb, 0x1a603d01);
const GET_USER_ACHIEVEMENT: Method = method!("GetUserAchievement", 26, 0xf54b3a69, 0xf83240a9);
const RESET_ALL_STATS: Method = method!("ResetAllStats", 28, 0x55d31b11, 0x58bb5c56);
const GET_NUM_ACHIEVED_ACHIEVEMENTS: Method =
    method!("GetNumAchievedAchievements", 41, 0xdfc6fd40, 0xe2b898ab);
const REQUEST_GLOBAL_ACHIEVEMENT_PERCENTAGES: Method = method!(
    "RequestGlobalAchievementPercentages",
    44,
    0xa277c08e,
    0xa56a96fe
);
const GET_ACHIEVEMENT_ACHIEVED_PERCENT: Method =
    method!("GetAchievementAchievedPercent", 47, 0x047d012c, 0x077778bb);

/// `F` must be the `unsafe extern "C" fn` type of the slot `ptr` came from.
unsafe fn as_fn_ptr<F: Copy>(ptr: *const c_void) -> F {
    const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
    unsafe { std::mem::transmute_copy::<*const c_void, F>(&ptr) }
}

impl ClientUserStatsMapMethods {
    /// A method whose stub is gone or was re-signed is left out, so only the
    /// features that call it stop working.
    pub unsafe fn resolve(this: This) -> Self {
        let vtable = unsafe { (*this).vtable };
        let locate = |m: &Method| -> Option<*const c_void> {
            let Some(slot) =
                (unsafe { find_slot_by_hash(vtable, m.expected_slot, SLOT_SEARCH_RADIUS, m.hash) })
            else {
                eprintln!(
                    "[STATS MAP] {} not found, this Steam client changed it; features using it are unavailable",
                    m.name
                );
                return None;
            };
            if slot != m.expected_slot {
                dev_println!(
                    "STATS MAP",
                    "{} at slot {slot}, expected {}",
                    m.name,
                    m.expected_slot
                );
            }
            Some(unsafe { *vtable.add(slot) })
        };
        macro_rules! resolve {
            ($m:expr) => {
                locate(&$m).map(|ptr| unsafe { as_fn_ptr(ptr) })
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
