use syathir_orm::seeder::faker::{self, Faker};

#[test]
fn test_faker_deterministic_with_seed() {
    let faker1 = Faker::with_seed(12345);
    let faker2 = Faker::with_seed(12345);

    assert_eq!(faker1.name(), faker2.name());
    assert_eq!(faker1.email(), faker2.email());
    assert_eq!(faker1.phone(), faker2.phone());
    assert_eq!(faker1.company(), faker2.company());
    assert_eq!(faker1.city(), faker2.city());
    assert_eq!(faker1.address(), faker2.address());
    assert_eq!(faker1.sentence(), faker2.sentence());
    assert_eq!(faker1.uuid_v4(), faker2.uuid_v4());
    assert_eq!(
        faker1.number_between(10, 100),
        faker2.number_between(10, 100)
    );
    assert_eq!(faker1.boolean(), faker2.boolean());
}

#[test]
fn test_faker_random_generation() {
    let faker = Faker::new();

    let name = faker.name();
    assert!(!name.is_empty());
    assert!(name.contains(' '));

    let email = faker.email();
    assert!(email.contains('@'));
    assert!(
        email.ends_with(".com")
            || email.ends_with(".test")
            || email.ends_with(".dev")
            || email.ends_with(".org")
            || email.ends_with(".net"),
        "unexpected email domain: {email}"
    );

    let phone = faker.phone();
    assert!(
        phone.starts_with("+1") || phone.starts_with("+44") || phone.starts_with("+65"),
        "unexpected phone format: {phone}"
    );

    let id_faker = Faker::with_locale("id");
    let id_phone = id_faker.phone();
    assert!(id_phone.starts_with("08") || id_phone.starts_with("+62"));

    let num = faker.number_between(50, 60);
    assert!((50..=60).contains(&num));

    let float = faker.float_between(1.5, 2.5);
    assert!((1.5..=2.5).contains(&float));

    let sentence = faker.sentence();
    assert!(sentence.ends_with('.'));
    assert!(sentence.chars().next().unwrap().is_ascii_uppercase());

    let paragraph = faker.paragraph();
    assert!(paragraph.contains('.'));

    let uuid = faker.uuid_v4();
    assert_eq!(uuid.len(), 36);
    assert_eq!(uuid.chars().filter(|c| *c == '-').count(), 4);
}

#[test]
fn test_global_faker_helpers() {
    let name = faker::name();
    assert!(!name.is_empty());

    let email = faker::email();
    assert!(email.contains('@'));

    let comp = faker::company();
    assert!(!comp.is_empty());

    let num = faker::number_between(1, 10);
    assert!((1..=10).contains(&num));

    let addr = faker::address();
    assert!(!addr.is_empty());
}
