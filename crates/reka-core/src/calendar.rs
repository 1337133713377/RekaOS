//! Days, weeks and months, for the calendar of the status bar.

/// A day of the Gregorian calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    /// From 1 to 12.
    pub month: u8,
    /// From 1.
    pub day: u8,
}

/// Days in 400 years, after which everything repeats.
const ERA: i64 = 146_097;
/// From the first of March of year 0 to the first of January of 1970.
const EPOCH: i64 = 719_468;

impl Date {
    /// How many days after the first of January of 1970.
    fn number(self) -> i64 {
        // Years that start in March have their leap day at the end.
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let month = (i64::from(self.month) + 9) % 12;
        let (era, year) = (year.div_euclid(400), year.rem_euclid(400));
        let day = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        era * ERA + year * 365 + year / 4 - year / 100 + day - EPOCH
    }

    fn from_number(number: i64) -> Self {
        let number = number + EPOCH;
        let (era, day) = (number.div_euclid(ERA), number.rem_euclid(ERA));
        let year = (day - day / 1460 + day / 36_524 - day / (ERA - 1)) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let day = (day - (153 * month + 2) / 5 + 1) as u8;
        let month = (month + 2) % 12 + 1;
        let year = (year + era * 400 + i64::from(month <= 2)) as i32;
        Self { year, month: month as u8, day }
    }

    /// Some days later, or earlier.
    pub fn plus(self, days: i64) -> Self {
        Self::from_number(self.number() + days)
    }

    /// From 0 for Monday to 6 for Sunday.
    pub fn weekday(self) -> u8 {
        // The first of January of 1970 was a Thursday.
        (self.number() + 3).rem_euclid(7) as u8
    }

    /// The number of its week in the year, as in ISO 8601: weeks start on Monday, and belong
    /// to the year that has most of their days.
    pub fn week(self) -> u8 {
        let thursday = self.plus(3 - i64::from(self.weekday()));
        let first = Self { month: 1, day: 1, ..thursday };
        ((thursday.number() - first.number()) / 7 + 1) as u8
    }

    pub fn month(self) -> Month {
        Month { year: self.year, month: self.month }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    /// From 1 to 12.
    pub month: u8,
}

impl Month {
    /// Years that can be displayed: those that the system can write.
    const YEARS: std::ops::RangeInclusive<i32> = 1601..=9999;

    /// Some months later, or earlier, as long as the system knows them.
    pub fn plus(self, months: i32) -> Self {
        let all = self.year * 12 + i32::from(self.month) - 1 + months;
        let (year, month) = (all.div_euclid(12), all.rem_euclid(12) as u8 + 1);
        if Self::YEARS.contains(&year) {
            Self { year, month }
        } else {
            self
        }
    }

    /// The weeks that have its days, and always six of them. `first` is the day that starts
    /// a week, from 0 for Monday.
    pub fn weeks(self, first: u8) -> [[Date; 7]; 6] {
        let start = Date { year: self.year, month: self.month, day: 1 };
        let before = (start.weekday() + 7 - first % 7) % 7;
        let day = |n: usize| start.plus(n as i64 - i64::from(before));
        std::array::from_fn(|week| std::array::from_fn(|weekday| day(week * 7 + weekday)))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const fn date(year: i32, month: u8, day: u8) -> Date {
        Date { year, month, day }
    }

    #[test]
    fn known_days() {
        assert_eq!(date(1970, 1, 1).number(), 0);
        assert_eq!(date(2000, 3, 1).number(), 11_017);
        assert_eq!(date(2024, 2, 28).plus(1), date(2024, 2, 29));
        assert_eq!(date(2023, 2, 28).plus(1), date(2023, 3, 1));
        assert_eq!(date(2100, 2, 28).plus(1), date(2100, 3, 1));
        assert_eq!(date(2025, 1, 1).plus(-1), date(2024, 12, 31));
        // A Tuesday, then a Wednesday and a Sunday.
        assert_eq!(date(2024, 12, 24).weekday(), 1);
        assert_eq!(date(2026, 12, 23).weekday(), 2);
        assert_eq!(date(1600, 12, 31).weekday(), 6);
    }

    #[test]
    fn weeks_belong_to_one_year() {
        // From the text of the standard, and the years with 53 weeks.
        let weeks = [
            (date(2005, 1, 1), 53),
            (date(2005, 1, 2), 53),
            (date(2005, 12, 31), 52),
            (date(2007, 1, 1), 1),
            (date(2008, 12, 29), 1),
            (date(2009, 12, 31), 53),
            (date(2010, 1, 3), 53),
            (date(2010, 1, 4), 1),
            (date(2026, 12, 23), 52),
            (date(2026, 12, 31), 53),
        ];
        for (day, week) in weeks {
            assert_eq!(day.week(), week, "{day:?}");
        }
    }

    #[test]
    fn a_month_starts_on_the_right_column() {
        let december = Month { year: 2026, month: 12 };
        let weeks = december.weeks(0);
        assert_eq!(weeks[0][0], date(2026, 11, 30));
        assert_eq!(weeks[0][1], date(2026, 12, 1));
        assert_eq!(weeks[3][2], date(2026, 12, 23));
        // From Sunday.
        assert_eq!(december.weeks(6)[0][0], date(2026, 11, 29));
        assert_eq!(december.plus(1), Month { year: 2027, month: 1 });
        assert_eq!(december.plus(-12), Month { year: 2025, month: 12 });
        let last = Month { year: 9999, month: 12 };
        assert_eq!(last.plus(1), last);
    }

    proptest! {
        #[test]
        fn days_follow_each_other(number in -200_000i64..3_000_000) {
            let day = Date::from_number(number);
            prop_assert_eq!(day.number(), number);
            let next = Date::from_number(number + 1);
            prop_assert!(day < next);
            prop_assert_eq!((day.weekday() + 1) % 7, next.weekday());
            prop_assert!((1..=12).contains(&day.month) && (1..=31).contains(&day.day));
            prop_assert!((1..=53).contains(&day.week()));
            let same_week = next.weekday() != 0;
            prop_assert_eq!(same_week, day.week() == next.week());
        }

        #[test]
        fn months_are_whole(year in 1601i32..=9999, month in 1u8..=12, first in 0u8..7) {
            let shown = Month { year, month };
            let weeks = shown.weeks(first);
            let days: Vec<Date> = weeks.iter().flatten().copied().collect();
            prop_assert!(days.windows(2).all(|two| two[0].plus(1) == two[1]));
            prop_assert!(weeks.iter().all(|week| week[0].weekday() == first));
            // Every day of the month, starting in the first week.
            let own: Vec<&Date> = days.iter().filter(|day| day.month() == shown).collect();
            prop_assert_eq!(own[0].day, 1);
            prop_assert_ne!(own[own.len() - 1].plus(1).month, month);
            prop_assert!(weeks[0].contains(own[0]));
            // There is nothing after the last one.
            let next = shown.plus(1);
            prop_assert!(next == shown || next.plus(-1) == shown);
        }
    }
}
