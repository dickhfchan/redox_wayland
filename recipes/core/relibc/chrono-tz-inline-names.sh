#!/usr/bin/env bash
# chrono-tz-inline-names.sh CRATE_DIR
#
# Make the time zone tables of a copy of chrono-tz 0.10 read-only data.
#
# Each of their 65578 rows had a pointer to the zone's abbreviation ("GMT"), which the
# dynamic linker adjusts. That put 1 MB into the part of libc.so that every process copies
# and relocates when it starts. The letters (5 at most) are now in the row itself, which then
# has nothing to adjust, so all processes share the pages of the file.
set -euo pipefail
cd "$1"

row='^( *\(-?[0-9]+, )FixedTimespan \{ utc_offset: (-?[0-9]+), dst_offset: (-?[0-9]+), name: (None|Some\("[^"]{1,7}"\)) \}\),$'
# grep fails if it counts none
rows=$(grep -cE "$row" src/prebuilt/timezones.rs || true)
sets=$(grep -c 'const REST: &\[(i64, FixedTimespan)\]' src/prebuilt/timezones.rs || true)
others=$(grep -c 'first: FixedTimespan {' src/prebuilt/timezones.rs || true)
all=$(grep -c 'FixedTimespan {' src/prebuilt/timezones.rs || true)
if [ "$rows" -lt 10000 ] || [ "$sets" -ne "$others" ] || [ $((rows + others)) -ne "$all" ]; then
    echo "$0: unknown format of the chrono-tz tables ($rows rows, $sets sets, $all in all)" >&2
    exit 1
fi

sed -E -i \
    -e "s/$row/\1StoredTimespan::new(\2, \3, \4)),/" \
    -e 's/const REST: &\[\(i64, FixedTimespan\)\]/const REST: \&[(i64, StoredTimespan)]/' \
    -e 's/^use crate::timezone_impl::\{TimeSpans, /&StoredTimespan, /' \
    src/prebuilt/timezones.rs
sed -i \
    -e "s/pub rest: &'static \[(i64, FixedTimespan)\],/pub rest: \&'static [(i64, StoredTimespan)],/" \
    -e 's/^            self.rest\[index - 1\]\.1$/            self.rest[index - 1].1.load()/' \
    src/timezone_impl.rs
cat >> src/timezone_impl.rs <<'EOF'

/// A [`FixedTimespan`] without pointers
#[derive(Copy, Clone)]
pub struct StoredTimespan {
    utc_offset: i32,
    dst_offset: i32,
    name: [u8; 7],
    /// 0 if there is no name
    name_len: u8,
}

impl StoredTimespan {
    pub const fn new(utc_offset: i32, dst_offset: i32, name: Option<&str>) -> Self {
        let mut stored = StoredTimespan {
            utc_offset,
            dst_offset,
            name: [0; 7],
            name_len: 0,
        };
        if let Some(name) = name {
            let mut i = 0;
            while i < name.len() {
                stored.name[i] = name.as_bytes()[i];
                i += 1;
            }
            stored.name_len = i as u8;
        }
        stored
    }

    fn load(&'static self) -> FixedTimespan {
        FixedTimespan {
            utc_offset: self.utc_offset,
            dst_offset: self.dst_offset,
            name: match self.name_len {
                0 => None,
                len => core::str::from_utf8(&self.name[..len as usize]).ok(),
            },
        }
    }
}
EOF
