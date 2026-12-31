use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Enumeration of `FakerLocale` variants for faker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakerLocale {
    En,
    Id,
}

impl FakerLocale {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "id" | "id-id" | "id_id" => Self::Id,
            _ => Self::En,
        }
    }
}

const FIRST_NAMES_EN: &[&str] = &[
    "John", "Jane", "Michael", "Sarah", "David", "Emily", "James", "Jessica", "Daniel", "Amanda",
    "Alex", "Lucas", "Sophia", "Liam", "Emma", "Noah", "Olivia", "Ethan", "Ava", "Mason",
    "Isabella", "Benjamin",
];

const FIRST_NAMES_ID: &[&str] = &[
    "Budi", "Siti", "Agus", "Dewi", "Hendra", "Rina", "Rizky", "Putri", "Bayu", "Fajar", "Nadia",
    "Aditya", "Lestari", "Eko", "Maya", "Dimas",
];

const LAST_NAMES_EN: &[&str] = &[
    "Smith", "Johnson", "Williams", "Brown", "Jones", "Garcia", "Miller", "Davis", "Taylor",
    "Anderson", "Thomas", "Jackson", "White", "Harris", "Martin", "Clark", "Lewis", "Robinson",
    "Walker", "Young", "Lee", "Kim",
];

const LAST_NAMES_ID: &[&str] = &[
    "Santoso", "Wijaya", "Kusuma", "Hidayat", "Saputra", "Pratama", "Setiawan", "Nugroho",
    "Siregar", "Halim", "Gunawan", "Utama", "Rahman", "Hartono",
];

const COMPANIES_EN: &[&str] = &[
    "Acme Corp",
    "Nexus Dynamics",
    "Globex Systems",
    "Wayne Enterprises",
    "Cyberdyne Systems",
    "Initech Solutions",
    "Northwind Traders",
    "Hooli Inc",
    "Apex Innovations",
    "Vanguard Labs",
    "Summit Logistics",
    "Horizon Software",
];

const COMPANIES_ID: &[&str] = &[
    "Surya Cipta",
    "Nusantara Digital",
    "Maju Bersama",
    "Karya Mandiri",
    "Prima Logistik",
    "Cahaya Abadi",
    "Sentosa Jaya",
    "Bintang Timur",
];

const JOB_TITLES: &[&str] = &[
    "Software Engineer",
    "Backend Developer",
    "Frontend Developer",
    "Fullstack Engineer",
    "Product Manager",
    "DevOps Engineer",
    "Data Analyst",
    "UI/UX Designer",
    "QA Engineer",
    "Solutions Architect",
    "Engineering Manager",
    "CTO",
];

const CITIES_EN: &[&str] = &[
    "London",
    "New York",
    "San Francisco",
    "Singapore",
    "Tokyo",
    "Sydney",
    "Berlin",
    "Amsterdam",
    "Toronto",
    "Austin",
    "Seattle",
    "Dublin",
];

const CITIES_ID: &[&str] = &[
    "Jakarta",
    "Bandung",
    "Surabaya",
    "Yogyakarta",
    "Medan",
    "Denpasar",
    "Semarang",
    "Makassar",
];

const COUNTRIES_EN: &[&str] = &[
    "United States",
    "United Kingdom",
    "Singapore",
    "Japan",
    "Germany",
    "Netherlands",
    "Australia",
    "Canada",
    "South Korea",
    "France",
];

const COUNTRIES_ID: &[&str] = &["Indonesia", "Singapore", "Malaysia", "Japan", "Australia"];

const STREET_PREFIXES_EN: &[&str] = &[
    "Baker Street",
    "Wall Street",
    "Broadway",
    "Market Street",
    "Sunset Boulevard",
    "Fifth Avenue",
    "High Street",
    "Oak Avenue",
];

const STREET_PREFIXES_ID: &[&str] = &[
    "Jl. Sudirman",
    "Jl. Thamrin",
    "Jl. Gatot Subroto",
    "Jl. Asia Afrika",
    "Jl. Diponegoro",
    "Jl. Malioboro",
    "Jl. Ahmad Yani",
];

const LOREM_WORDS: &[&str] = &[
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
    "incididunt",
    "ut",
    "labore",
    "et",
    "dolore",
    "magna",
    "aliqua",
    "enim",
    "ad",
    "minim",
    "veniam",
    "quis",
    "nostrud",
    "exercitation",
    "ullamco",
    "laboris",
    "nisi",
    "aliquip",
    "ex",
    "ea",
    "commodo",
    "consequat",
    "duis",
    "aute",
    "irure",
    "in",
    "reprehenderit",
    "voluptate",
    "velit",
    "esse",
    "cillum",
    "fugiat",
    "nulla",
    "pariatur",
    "excepteur",
    "sint",
    "occaecat",
    "cupidatat",
    "non",
    "proident",
    "sunt",
    "culpa",
    "qui",
    "officia",
    "deserunt",
    "mollit",
    "anim",
    "id",
    "est",
    "laborum",
];

/// `Faker` type for faker.
pub struct Faker {
    state: AtomicU64,
    locale: FakerLocale,
}

impl Default for Faker {
    fn default() -> Self {
        Self::new()
    }
}

impl Faker {
    pub fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x853c49e6748fea9b, |d| d.as_nanos() as u64);
        Self {
            state: AtomicU64::new(nanos ^ 0x9e3779b97f4a7c15),
            locale: FakerLocale::En,
        }
    }

    pub fn with_seed(seed: u64) -> Self {
        Self {
            state: AtomicU64::new(seed ^ 0x9e3779b97f4a7c15),
            locale: FakerLocale::En,
        }
    }

    pub fn with_locale(locale: &str) -> Self {
        let mut f = Self::new();
        f.locale = FakerLocale::parse(locale);
        f
    }

    pub fn locale(mut self, locale: &str) -> Self {
        self.locale = FakerLocale::parse(locale);
        self
    }

    pub fn seed(&self, seed: u64) {
        self.state
            .store(seed ^ 0x9e3779b97f4a7c15, Ordering::Relaxed);
    }

    pub fn next_u64(&self) -> u64 {
        loop {
            let current = self.state.load(Ordering::Relaxed);
            let next = current.wrapping_add(0x9e3779b97f4a7c15);
            if self
                .state
                .compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                let mut z = next;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
                return z ^ (z >> 31);
            }
        }
    }

    pub fn random_element<'a, T>(&self, slice: &'a [T]) -> &'a T {
        assert!(
            !slice.is_empty(),
            "Cannot pick random element from empty slice"
        );
        let idx = (self.next_u64() % (slice.len() as u64)) as usize;
        &slice[idx]
    }

    pub fn number_between(&self, min: i64, max: i64) -> i64 {
        if min >= max {
            return min;
        }
        let range = (max as i128 - min as i128 + 1) as u128;
        let offset = ((self.next_u64() as u128) | ((self.next_u64() as u128) << 64)) % range;
        (min as i128 + offset as i128) as i64
    }

    pub fn float_between(&self, min: f64, max: f64) -> f64 {
        if min >= max {
            return min;
        }
        let fraction = (self.next_u64() as f64) / (u64::MAX as f64);
        min + fraction * (max - min)
    }

    pub fn boolean(&self) -> bool {
        (self.next_u64() & 1) == 1
    }

    pub fn boolean_with_probability(&self, probability: f64) -> bool {
        self.float_between(0.0, 1.0) < probability
    }

    pub fn first_name(&self) -> &'static str {
        let pool = match self.locale {
            FakerLocale::Id => FIRST_NAMES_ID,
            FakerLocale::En => FIRST_NAMES_EN,
        };
        self.random_element::<&str>(pool)
    }

    pub fn last_name(&self) -> &'static str {
        let pool = match self.locale {
            FakerLocale::Id => LAST_NAMES_ID,
            FakerLocale::En => LAST_NAMES_EN,
        };
        self.random_element::<&str>(pool)
    }

    pub fn name(&self) -> String {
        format!("{} {}", self.first_name(), self.last_name())
    }

    pub fn email(&self) -> String {
        let domains = ["example.com", "example.org", "mail.test", "example.net"];
        let user = self.username();
        let domain = self.random_element(&domains);
        format!("{user}@{domain}")
    }

    pub fn username(&self) -> String {
        let first = self.first_name().to_lowercase();
        let num = self.number_between(10, 9999);
        format!("{first}{num}")
    }

    pub fn phone(&self) -> String {
        let prefixes = match self.locale {
            FakerLocale::Id => &["+62812", "+62813", "+62821", "+62856", "+62878"][..],
            FakerLocale::En => &["+1555", "+4420", "+6561"][..],
        };
        let prefix = self.random_element(prefixes);
        let suffix = self.number_between(1000000, 9999999);
        format!("{prefix}{suffix}")
    }

    pub fn company(&self) -> String {
        let pool = match self.locale {
            FakerLocale::Id => COMPANIES_ID,
            FakerLocale::En => COMPANIES_EN,
        };
        self.random_element(pool).to_string()
    }

    pub fn job_title(&self) -> &'static str {
        self.random_element::<&str>(JOB_TITLES)
    }

    pub fn city(&self) -> &'static str {
        let pool = match self.locale {
            FakerLocale::Id => CITIES_ID,
            FakerLocale::En => CITIES_EN,
        };
        self.random_element::<&str>(pool)
    }

    pub fn country(&self) -> &'static str {
        let pool = match self.locale {
            FakerLocale::Id => COUNTRIES_ID,
            FakerLocale::En => COUNTRIES_EN,
        };
        self.random_element::<&str>(pool)
    }

    pub fn address(&self) -> String {
        let pool = match self.locale {
            FakerLocale::Id => STREET_PREFIXES_ID,
            FakerLocale::En => STREET_PREFIXES_EN,
        };
        let street = self.random_element(pool);
        let num = self.number_between(1, 250);
        let city = self.city();
        match self.locale {
            FakerLocale::Id => format!("{street} No. {num}, {city}"),
            FakerLocale::En => format!("{num} {street}, {city}"),
        }
    }

    pub fn word(&self) -> &'static str {
        self.random_element::<&str>(LOREM_WORDS)
    }

    pub fn words(&self, count: usize) -> Vec<&'static str> {
        (0..count).map(|_| self.word()).collect()
    }

    pub fn sentence(&self) -> String {
        let count = self.number_between(6, 12) as usize;
        let mut words = self.words(count);
        if words.is_empty() {
            return String::from("Lorem ipsum.");
        }
        let first = words.remove(0);
        let mut first_cap = first.to_string();
        if let Some(c) = first_cap.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        let rest = words.join(" ");
        if rest.is_empty() {
            format!("{first_cap}.")
        } else {
            format!("{first_cap} {rest}.")
        }
    }

    pub fn paragraph(&self) -> String {
        let sentences = self.number_between(3, 5) as usize;
        (0..sentences)
            .map(|_| self.sentence())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn uuid_v4(&self) -> String {
        let r1 = self.next_u64();
        let r2 = self.next_u64();
        let b = [
            (r1 >> 56) as u8,
            (r1 >> 48) as u8,
            (r1 >> 40) as u8,
            (r1 >> 32) as u8,
            (r1 >> 24) as u8,
            (r1 >> 16) as u8,
            ((r1 >> 8) as u8 & 0x0f) | 0x40,
            r1 as u8,
            ((r2 >> 56) as u8 & 0x3f) | 0x80,
            (r2 >> 48) as u8,
            (r2 >> 40) as u8,
            (r2 >> 32) as u8,
            (r2 >> 24) as u8,
            (r2 >> 16) as u8,
            (r2 >> 8) as u8,
            r2 as u8,
        ];
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    }
}

static GLOBAL_FAKER: Faker = Faker {
    state: AtomicU64::new(0x2545F4914F6CDD1D),
    locale: FakerLocale::En,
};

pub fn name() -> String {
    GLOBAL_FAKER.name()
}

pub fn first_name() -> &'static str {
    GLOBAL_FAKER.first_name()
}

pub fn last_name() -> &'static str {
    GLOBAL_FAKER.last_name()
}

pub fn email() -> String {
    GLOBAL_FAKER.email()
}

pub fn username() -> String {
    GLOBAL_FAKER.username()
}

pub fn phone() -> String {
    GLOBAL_FAKER.phone()
}

pub fn company() -> String {
    GLOBAL_FAKER.company()
}

pub fn job_title() -> &'static str {
    GLOBAL_FAKER.job_title()
}

pub fn city() -> &'static str {
    GLOBAL_FAKER.city()
}

pub fn country() -> &'static str {
    GLOBAL_FAKER.country()
}

pub fn address() -> String {
    GLOBAL_FAKER.address()
}

pub fn number_between(min: i64, max: i64) -> i64 {
    GLOBAL_FAKER.number_between(min, max)
}

pub fn boolean() -> bool {
    GLOBAL_FAKER.boolean()
}

pub fn sentence() -> String {
    GLOBAL_FAKER.sentence()
}

pub fn paragraph() -> String {
    GLOBAL_FAKER.paragraph()
}

pub fn uuid_v4() -> String {
    GLOBAL_FAKER.uuid_v4()
}
