//! Compact 1900–2100 Chinese Lunar calendar converter (~1.2 KB static table, zero heap deps).

/// Packed bitfield per lunar year (1900..=2100):
/// - bits 0..=3: leap month number (0 = no leap month, 1..=12 = leap month)
/// - bits 4..=15: 12 bits for regular months 1..=12 (bit 15 = month 1, bit 4 = month 12; 1 = 30 days, 0 = 29 days)
/// - bit 16: leap month length (1 = 30 days, 0 = 29 days)
const LUNAR_INFO: [u32; 201] = [
    0x04bd8, 0x04ae0, 0x0a570, 0x054d5, 0x0d260, 0x0d950, 0x16554, 0x056a0, 0x09ad0, 0x055d2,
    0x04ae0, 0x0a5b6, 0x0a4d0, 0x0d250, 0x1d255, 0x0b540, 0x0d6a0, 0x0ada2, 0x095b0, 0x14977,
    0x04970, 0x0a4b0, 0x0b4b5, 0x06a50, 0x06d40, 0x1ab54, 0x02b60, 0x09570, 0x052f2, 0x04970,
    0x06566, 0x0d4a0, 0x0ea50, 0x06e95, 0x05ad0, 0x02b60, 0x186e3, 0x092e0, 0x1c8d7, 0x0c950,
    0x0d4a0, 0x1d8a6, 0x0b550, 0x056a0, 0x1a5b4, 0x025d0, 0x092d0, 0x0d2b2, 0x0a950, 0x0b557,
    0x06ca0, 0x0b550, 0x15355, 0x04da0, 0x0a5b0, 0x14573, 0x052b0, 0x0a9a8, 0x0e950, 0x06aa0,
    0x0aea6, 0x0ab50, 0x04b60, 0x0aae4, 0x0a570, 0x05260, 0x0f263, 0x0d950, 0x05b57, 0x056a0,
    0x096d0, 0x04dd5, 0x04ad0, 0x0a4d0, 0x0d4d4, 0x0d250, 0x0d558, 0x0b540, 0x0b6a0, 0x195a6,
    0x095b0, 0x049b0, 0x0a974, 0x0a4b0, 0x0b27a, 0x06a50, 0x06d40, 0x0af46, 0x0ab60, 0x09570,
    0x04af5, 0x04970, 0x064b0, 0x074a3, 0x0ea50, 0x06b58, 0x05ac0, 0x0ab60, 0x096d5, 0x092e0,
    0x0c960, 0x0d954, 0x0d4a0, 0x0da50, 0x07552, 0x056a0, 0x0abb7, 0x025d0, 0x092d0, 0x0cab5,
    0x0a950, 0x0b4a0, 0x0baa4, 0x0ad50, 0x055d9, 0x04ba0, 0x0a5b0, 0x15176, 0x052b0, 0x0a930,
    0x07954, 0x06aa0, 0x0ad50, 0x05b52, 0x04b60, 0x0a6e6, 0x0a4e0, 0x0d260, 0x0ea65, 0x0d530,
    0x05aa0, 0x076a3, 0x096d0, 0x04afb, 0x04ad0, 0x0a4d0, 0x1d0b6, 0x0d250, 0x0d520, 0x0dd45,
    0x0b5a0, 0x056d0, 0x055b2, 0x049b0, 0x0a577, 0x0a4b0, 0x0aa50, 0x1b255, 0x06d20, 0x0ada0,
    0x14b63, 0x09370, 0x049f8, 0x04970, 0x064b0, 0x168a6, 0x0ea50, 0x06b20, 0x1a6c4, 0x0aae0,
    0x092e0, 0x0d2e3, 0x0c960, 0x0d557, 0x0d4a0, 0x0da50, 0x05d55, 0x056a0, 0x0a6d0, 0x055d4,
    0x052d0, 0x0a9b8, 0x0a950, 0x0b4a0, 0x0b6a6, 0x0ad50, 0x055a0, 0x0aba4, 0x0a5b0, 0x052b0,
    0x0b273, 0x06930, 0x07337, 0x06aa0, 0x0ad50, 0x14b55, 0x04b60, 0x0a570, 0x054e4, 0x0d160,
    0x0e968, 0x0d520, 0x0daa0, 0x16aa6, 0x056d0, 0x04ae0, 0x0a9d4, 0x0a2d0, 0x0d150, 0x0f252,
    0x0d520,
];

const STEMS: [&str; 10] = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];
const BRANCHES: [&str; 12] = ["子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥"];
const MONTHS: [&str; 12] = ["正", "二", "三", "四", "五", "六", "七", "八", "九", "十", "冬", "腊"];
const DAYS: [&str; 30] = [
    "初一", "初二", "初三", "初四", "初五", "初六", "初七", "初八", "初九", "初十",
    "十一", "十二", "十三", "十四", "十五", "十六", "十七", "十八", "十九", "二十",
    "廿一", "廿二", "廿三", "廿四", "廿五", "廿六", "廿七", "廿八", "廿九", "三十",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LunarDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub is_leap: bool,
}

fn leap_month(y: i32) -> u8 {
    (LUNAR_INFO[(y - 1900) as usize] & 0xF) as u8
}

fn leap_days(y: i32) -> i32 {
    if leap_month(y) != 0 {
        if (LUNAR_INFO[(y - 1900) as usize] & 0x10000) != 0 { 30 } else { 29 }
    } else {
        0
    }
}

fn month_days(y: i32, m: u8) -> i32 {
    if (LUNAR_INFO[(y - 1900) as usize] & (0x10000 >> m)) != 0 { 30 } else { 29 }
}

fn year_days(y: i32) -> i32 {
    let mut sum = 348;
    let info = LUNAR_INFO[(y - 1900) as usize];
    let mut mask = 0x8000;
    while mask > 0x8 {
        if (info & mask) != 0 {
            sum += 1;
        }
        mask >>= 1;
    }
    sum + leap_days(y)
}

/// Days since 1900-01-31 (Julian day formula, O(1)).
fn days_from_base(y: i32, m: u8, d: u8) -> i32 {
    fn jdn(y: i32, m: i32, d: i32) -> i32 {
        let a = (14 - m) / 12;
        let yy = y + 4800 - a;
        let mm = m + 12 * a - 3;
        d + (153 * mm + 2) / 5 + 365 * yy + yy / 4 - yy / 100 + yy / 400 - 32045
    }
    jdn(y, m as i32, d as i32) - jdn(1900, 1, 31)
}

pub fn from_solar(y: i32, m: u8, d: u8) -> Option<LunarDate> {
    if !(1900..=2100).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut offset = days_from_base(y, m, d);
    if offset < 0 {
        return None;
    }
    let mut ly = 1900;
    while ly <= 2100 {
        let yd = year_days(ly);
        if offset < yd {
            break;
        }
        offset -= yd;
        ly += 1;
    }
    if ly > 2100 {
        return None;
    }
    let lm_leap = leap_month(ly);
    let mut is_leap = false;
    let mut lm = 1u8;
    while lm <= 12 {
        let md = if is_leap {
            leap_days(ly)
        } else {
            month_days(ly, lm)
        };
        if offset < md {
            break;
        }
        offset -= md;
        if lm_leap > 0 && lm == lm_leap && !is_leap {
            is_leap = true;
        } else {
            if is_leap {
                is_leap = false;
            }
            lm += 1;
        }
    }
    Some(LunarDate {
        year: ly,
        month: lm.clamp(1, 12),
        day: (offset + 1).clamp(1, 30) as u8,
        is_leap,
    })
}

impl LunarDate {
    /// Short form for menu bar: e.g. "冬月十四" or "闰六月初三".
    pub fn short(&self) -> String {
        let leap = if self.is_leap { "闰" } else { "" };
        format!("{}{}月{}", leap, MONTHS[(self.month - 1) as usize], DAYS[(self.day - 1) as usize])
    }

    /// Calendar cell label: month name on day 1 ("冬月" / "闰六月"), otherwise day ("十四").
    pub fn cell(&self) -> String {
        if self.day == 1 {
            let leap = if self.is_leap { "闰" } else { "" };
            format!("{}{}月", leap, MONTHS[(self.month - 1) as usize])
        } else {
            DAYS[(self.day - 1) as usize].to_string()
        }
    }

    /// Full form for calendar header: e.g. "丙午年冬月十四".
    pub fn full(&self) -> String {
        let idx = (self.year - 1900 + 36).rem_euclid(60) as usize;
        format!("{}{}年{}", STEMS[idx % 10], BRANCHES[idx % 12], self.short())
    }
}

/// Returns today's short lunar label (e.g. "冬月十四"), or empty if out of range.
pub fn today_short() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    from_solar(t.wYear as i32, t.wMonth as u8, t.wDay as u8)
        .map(|l| l.short())
        .unwrap_or_default()
}
