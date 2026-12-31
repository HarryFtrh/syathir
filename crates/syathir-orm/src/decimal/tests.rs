use super::*;

#[test]
fn exact_decimal_arithmetic_and_rounding() {
    let a: Decimal = "0.1".parse().unwrap();
    let b: Decimal = "0.2".parse().unwrap();
    let c: Decimal = "0.3".parse().unwrap();
    assert_eq!(a + b, c);
    assert_eq!((a + b).to_string(), "0.3");

    let price: Decimal = "12500.50".parse().unwrap();
    let qty: Decimal = "3".parse().unwrap();
    assert_eq!((price * qty).to_string(), "37501.50");

    let tax = (price * "0.11".parse::<Decimal>().unwrap()).round(2);
    assert_eq!(tax.to_string(), "1375.06");

    let neg: Decimal = "-0.05".parse().unwrap();
    assert_eq!(neg.to_string(), "-0.05");
    assert_eq!(
        (neg + "0.10".parse::<Decimal>().unwrap()).to_string(),
        "0.05"
    );
}

#[test]
fn serde_roundtrip_accepts_string_and_number() {
    let d: Decimal = "999999999999.99".parse().unwrap();
    let json = serde_json::to_string(&d).unwrap();
    assert_eq!(json, "\"999999999999.99\"");
    let parsed: Decimal = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, d);
    let from_num: Decimal = serde_json::from_str("42.5").unwrap();
    assert_eq!(from_num.to_string(), "42.5");
}

#[test]
fn checked_div_and_extreme_scale_alignment() {
    let ten: Decimal = "10".parse().unwrap();
    let four: Decimal = "4".parse().unwrap();
    assert_eq!(ten.checked_div(four, 2).unwrap().to_string(), "2.50");

    let one: Decimal = "1".parse().unwrap();
    let three: Decimal = "3".parse().unwrap();
    assert_eq!(one.checked_div(three, 4).unwrap().to_string(), "0.3333");

    let two: Decimal = "2".parse().unwrap();
    assert_eq!(two.checked_div(three, 4).unwrap().to_string(), "0.6667");

    let neg_one: Decimal = "-1".parse().unwrap();
    assert_eq!(neg_one.checked_div(two, 0).unwrap().to_string(), "-1");

    assert!(ten.checked_div(Decimal::zero(), 2).is_none());
    assert!(ten.checked_div(four, MAX_SCALE + 1).is_none());

    // Extreme scale difference (> 38) should not silently drop factor to 1
    let tiny = Decimal::new(1, 45);
    let sum = one + tiny;
    assert_eq!(sum.round(0), one);
}

#[test]
fn ord_is_exact_for_scale_over_38_and_extreme_values() {
    let one = Decimal::from_i64(1);
    let tiny_5 = Decimal::new(5, 45);
    let tiny_49 = Decimal::new(49, 46);
    let ten_45 = Decimal::new(10, 45);
    let one_44 = Decimal::new(1, 44);

    assert_eq!(tiny_5.cmp(&one), Ordering::Less);
    assert_eq!(one.cmp(&tiny_5), Ordering::Greater);
    assert_eq!(tiny_5.cmp(&tiny_49), Ordering::Greater);
    assert_eq!(ten_45.cmp(&one_44), Ordering::Equal);
    assert_eq!(
        Decimal::new(-1, 45).cmp(&Decimal::new(-2, 45)),
        Ordering::Greater
    );
    assert_eq!(Decimal::new(0, 80).cmp(&Decimal::zero()), Ordering::Equal);
    assert_eq!(
        Decimal::new(1, 255).cmp(&Decimal::new(2, 255)),
        Ordering::Less
    );
    assert_eq!(
        Decimal::new(i128::MIN, 0).cmp(&Decimal::new(i128::MIN + 1, 0)),
        Ordering::Less
    );
    assert_eq!(
        Decimal::new(i128::MIN, 255).cmp(&Decimal::zero()),
        Ordering::Less
    );
}

#[test]
fn checked_ops_reject_overflow_and_parse_i128_min() {
    let max = Decimal::new(i128::MAX, 0);
    let min = Decimal::new(i128::MIN, 0);
    let one = Decimal::from_i64(1);

    assert!(max.checked_add(one).is_none());
    assert!(min.checked_sub(one).is_none());
    assert!(max.checked_mul(Decimal::from_i64(2)).is_none());
    assert!(min.checked_div(Decimal::from_i64(-1), 0).is_none());
    assert!(min.checked_neg().is_none());
    assert!(min.checked_abs().is_none());

    let parsed_min: Decimal = "-170141183460469231731687303715884105728".parse().unwrap();
    assert_eq!(parsed_min.mantissa(), i128::MIN);
    assert_eq!(parsed_min.scale(), 0);
    let parsed_min_scaled: Decimal = "-170141183460469231731687303715884105.728".parse().unwrap();
    assert_eq!(parsed_min_scaled.mantissa(), i128::MIN);
    assert_eq!(parsed_min_scaled.scale(), 3);
    assert!("170141183460469231731687303715884105728"
        .parse::<Decimal>()
        .is_err());
    assert!("-170141183460469231731687303715884105729"
        .parse::<Decimal>()
        .is_err());
}

#[test]
fn serde_deserializes_json_numbers_from_raw_text() {
    // 32 significant digits would lose precision if routed through f64 (15-17 digits).
    let exact: Decimal = serde_json::from_str("12345678901234567890.123456789012").unwrap();
    assert_eq!(exact.to_string(), "12345678901234567890.123456789012");

    let min: Decimal = serde_json::from_str("-170141183460469231731687303715884105728").unwrap();
    assert_eq!(min.mantissa(), i128::MIN);

    let umax: Decimal = serde_json::from_str("18446744073709551615").unwrap();
    assert_eq!(umax.to_string(), "18446744073709551615");

    let from_val: Decimal = serde_json::from_value(serde_json::json!("77.05")).unwrap();
    assert_eq!(from_val.to_string(), "77.05");

    assert!(serde_json::from_str::<Decimal>("true").is_err());
    assert!(serde_json::from_str::<Decimal>("null").is_err());
    assert!(serde_json::from_str::<Decimal>("{}").is_err());
}

#[test]
fn rounding_modes_handle_ties_and_signed_values() {
    let d25: Decimal = "2.5".parse().unwrap();
    let d35: Decimal = "3.5".parse().unwrap();
    let dm25: Decimal = "-2.5".parse().unwrap();
    let d21: Decimal = "2.1".parse().unwrap();
    let dm21: Decimal = "-2.1".parse().unwrap();

    assert_eq!(d25.round_with(0, RoundingMode::HalfUp).to_string(), "3");
    assert_eq!(dm25.round_with(0, RoundingMode::HalfUp).to_string(), "-3");

    assert_eq!(d25.round_with(0, RoundingMode::HalfEven).to_string(), "2");
    assert_eq!(d35.round_with(0, RoundingMode::HalfEven).to_string(), "4");
    assert_eq!(dm25.round_with(0, RoundingMode::HalfEven).to_string(), "-2");

    assert_eq!(d21.round_with(0, RoundingMode::Floor).to_string(), "2");
    assert_eq!(dm21.round_with(0, RoundingMode::Floor).to_string(), "-3");

    assert_eq!(d21.round_with(0, RoundingMode::Ceil).to_string(), "3");
    assert_eq!(dm21.round_with(0, RoundingMode::Ceil).to_string(), "-2");

    // Scale difference > 38 (where pow10(diff) overflows i128)
    let neg_tiny = Decimal::new(-1, 45);
    let pos_tiny = Decimal::new(1, 45);
    assert_eq!(
        neg_tiny.round_with(0, RoundingMode::Floor),
        Decimal::new(-1, 0)
    );
    assert_eq!(
        pos_tiny.round_with(0, RoundingMode::Ceil),
        Decimal::new(1, 0)
    );
    assert_eq!(
        pos_tiny.round_with(0, RoundingMode::Floor),
        Decimal::new(0, 0)
    );
    assert_eq!(
        neg_tiny.round_with(0, RoundingMode::Ceil),
        Decimal::new(0, 0)
    );
    assert_eq!(
        neg_tiny.round_with(2, RoundingMode::Floor),
        Decimal::new(-1, 2)
    );
    assert_eq!(
        pos_tiny.round_with(2, RoundingMode::Ceil),
        Decimal::new(1, 2)
    );
}
