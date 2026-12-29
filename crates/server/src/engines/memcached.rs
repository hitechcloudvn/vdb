//! vCAS: Memcached thuần bộ nhớ, bắt buộc TLS và xác thực.
use super::*;

const UID: u64 = 11211;

pub fn spec(c: &Cluster, m: &Member) -> Result<ContainerSpec> {
    let mut s = c.base_spec(m)?;
    let leaf = c.leaf(m)?;
    s.cmd = ["memcached", "-U", "0", "-Z", "-o", "ssl_chain_cert=/vdb/tls.crt,ssl_key=/vdb/tls.key", "-Y", "/vdb/auth"].map(String::from).to_vec();
    s.cmd.extend([
        "-m".into(), (i64::from(m.ram_mb) * 85 / 100).to_string(),
        "-c".into(), c.param_or("max_connections", 4096),
        "-I".into(), format!("{}m", c.param_or("max_item_size_mb", 1)),
        "-t".into(), m.vcpu.clamp(1, 16).to_string(),
    ]);
    let auth: String = c.users.iter().map(|(u, pw)| format!("{}:{pw}\n", u.name)).collect();
    s.files = vec![
        file("/vdb/auth", auth, 0o400, UID),
        file("/vdb/tls.crt", leaf.cert, 0o444, UID),
        file("/vdb/tls.key", leaf.key, 0o400, UID),
    ];
    Ok(s)
}
