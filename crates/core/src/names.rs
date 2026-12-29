//! Định danh do khách đặt đi thẳng vào câu lệnh quản trị engine, nên chỉ nhận một tập ký tự hẹp.

const RESERVED: &[&str] = &[
    "postgres", "root", "admin", "mysql", "sys", "default", "template0", "template1", "public",
    "information_schema", "performance_schema", "test", "none", "user", "all", "kibanaserver",
];

/// Tên database hoặc user: chữ thường, số, gạch dưới; bắt đầu bằng chữ; tối đa 31 ký tự.
pub fn identifier(s: &str) -> Result<(), String> {
    let ok = (2..=31).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !ok {
        return Err("Tên gồm 2–31 ký tự a-z, 0-9 hoặc _, bắt đầu bằng chữ cái".into());
    }
    // "__" dành cho role nội bộ, tiền tố vdb_/pg_ dành cho hệ thống.
    if s.contains("__") || s.starts_with("vdb_") || s.starts_with("pg_") || RESERVED.contains(&s) {
        return Err(format!("Tên \"{s}\" được hệ thống dành riêng"));
    }
    Ok(())
}

/// Tên topic Kafka.
pub fn topic(s: &str) -> Result<(), String> {
    let ok = (1..=200).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    ok.then_some(())
        .ok_or_else(|| "Tên topic gồm a-z, A-Z, 0-9, dấu chấm, _ hoặc -, tối đa 200 ký tự".into())
}

/// Tên hiển thị của instance, project, token.
pub fn label(s: &str) -> Result<(), String> {
    let n = s.chars().count();
    if s.trim() != s || !(1..=63).contains(&n) || s.chars().any(char::is_control) {
        return Err("Tên dài 1–63 ký tự, không có khoảng trắng ở đầu hoặc cuối".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_injection_and_reserved() {
        for bad in ["a\"b", "a;drop", "Root", "root", "vdb_x", "a__b", "1ab", "", "a b", "é_a", "x'--"] {
            assert!(identifier(bad).is_err(), "{bad}");
        }
        assert!(identifier("shop_01").is_ok());
        assert!(topic("orders.v1").is_ok());
        for bad in ["--delete", "a b", "$(id)", ""] {
            assert!(topic(bad).is_err(), "{bad}");
        }
        assert!(label("CSDL bán hàng").is_ok() && label(" x").is_err());
    }
}
