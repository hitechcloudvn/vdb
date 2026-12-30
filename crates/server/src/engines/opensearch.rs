use super::*;
use serde_json::json;

const UID: u64 = 1000;
const CONF: &str = "/usr/share/opensearch/config";

const ROLES: &str = r#"---
_meta: {type: "roles", config_version: 2}
vdb_admin:
  reserved: true
  cluster_permissions: ["cluster_monitor", "cluster_composite_ops", "cluster_manage_index_templates", "cluster_manage_pipelines", "cluster:admin/opensearch/ml/*", "cluster:admin/opendistro/ism/*", "cluster:admin/opendistro/alerting/*"]
  index_permissions:
    - index_patterns: ["*"]
      allowed_actions: ["indices_all"]
vdb_readwrite:
  reserved: true
  cluster_permissions: ["cluster_monitor", "cluster_composite_ops"]
  index_permissions:
    - index_patterns: ["*"]
      allowed_actions: ["crud", "create_index", "indices_monitor"]
vdb_readonly:
  reserved: true
  cluster_permissions: ["cluster_monitor", "cluster_composite_ops_ro"]
  index_permissions:
    - index_patterns: ["*"]
      allowed_actions: ["read", "indices_monitor", "indices:admin/mappings/get", "indices:admin/get"]
"#;

pub fn spec(c: &Cluster, m: &Member) -> Result<ContainerSpec> {
    let mut s = c.base_spec(m)?;
    let node = c.leaf(m)?;
    // Chỉ chứng thư này gọi được API quản trị bảo mật; khoá nằm trong container, không giao cho khách.
    let admin_cn = format!("admin-{}", c.inst.id);
    let admin = c.ca.issue(&admin_cn, &[])?;
    let seeds = c.members.iter().map(|x| Ok(format!("\"{}:{}\"", c.host(x)?.address, c.port(x, "transport")?))).collect::<Result<Vec<_>>>()?.join(", ");
    let names = c.members.iter().map(|x| format!("\"node-{}\"", x.ordinal)).collect::<Vec<_>>().join(", ");
    let mut conf = format!(
        "cluster.name: \"{iid}\"\nnode.name: \"node-{ord}\"\nnetwork.host: 0.0.0.0\nnetwork.publish_host: {addr}\n\
         http.port: 9200\ntransport.port: 9300\ntransport.publish_port: {tp}\n\
         node.store.allow_mmap: false\nbootstrap.memory_lock: false\naction.auto_create_index: true\n\
         search.max_buckets: {buckets}\nindices.memory.index_buffer_size: {buf}%\n\
         plugins.security.ssl.transport.pemcert_filepath: node.crt\nplugins.security.ssl.transport.pemkey_filepath: node.key\n\
         plugins.security.ssl.transport.pemtrustedcas_filepath: ca.crt\nplugins.security.ssl.transport.enforce_hostname_verification: false\n\
         plugins.security.ssl.http.enabled: true\nplugins.security.ssl.http.clientauth_mode: OPTIONAL\n\
         plugins.security.ssl.http.pemcert_filepath: node.crt\nplugins.security.ssl.http.pemkey_filepath: node.key\n\
         plugins.security.ssl.http.pemtrustedcas_filepath: ca.crt\nplugins.security.allow_default_init_securityindex: true\n\
         plugins.security.nodes_dn: [\"CN={iid}\"]\nplugins.security.authcz.admin_dn: [\"CN={admin_cn}\"]\n\
         plugins.security.system_indices.enabled: true\n\
         plugins.security.system_indices.indices: [\".plugins-ml-config\", \".plugins-ml-connector\", \".plugins-ml-model\", \".opendistro-alerting-config\", \".opendistro-anomaly-detectors\"]\n",
        iid = c.inst.id, ord = m.ordinal, addr = c.host(m)?.address, tp = c.port(m, "transport")?,
        buckets = c.param_or("search_max_buckets", 65535), buf = c.param_or("indices_memory_percent", 10),
    );
    conf += &if c.members.len() == 1 {
        "discovery.type: single-node\n".to_string()
    } else {
        // Danh sách này chỉ được dùng khi cụm hình thành lần đầu.
        format!("discovery.seed_hosts: [{seeds}]\ncluster.initial_cluster_manager_nodes: [{names}]\n")
    };
    let heap = (m.ram_mb / 2).min(31 * 1024);
    s.env = vec![format!("OPENSEARCH_JAVA_OPTS=-Xms{heap}m -Xmx{heap}m"), "DISABLE_INSTALL_DEMO_CONFIG=true".into()];
    s.data_path = Some("/usr/share/opensearch/data");
    let meta = |t: &str| format!("---\n_meta: {{type: \"{t}\", config_version: 2}}\n");
    s.files = vec![
        file(&format!("{CONF}/opensearch.yml"), conf, 0o600, UID),
        file(&format!("{CONF}/opensearch-security/roles.yml"), ROLES, 0o600, UID),
        file(&format!("{CONF}/opensearch-security/internal_users.yml"), meta("internalusers"), 0o600, UID),
        file(&format!("{CONF}/opensearch-security/roles_mapping.yml"), meta("rolesmapping"), 0o600, UID),
        file(&format!("{CONF}/node.crt"), node.cert, 0o600, UID),
        file(&format!("{CONF}/node.key"), node.key, 0o600, UID),
        file(&format!("{CONF}/ca.crt"), c.ca.cert_pem.clone(), 0o600, UID),
        file(&format!("{CONF}/admin.crt"), admin.cert, 0o600, UID),
        file(&format!("{CONF}/admin.key"), admin.key, 0o600, UID),
    ];
    Ok(s)
}

pub(super) async fn api(c: &Cluster, m: &Member, method: &str, path: &str, body: &str) -> Result<String> {
    c.sh(m, &format!(
        "curl -sS --fail-with-body -m 25 --cacert {CONF}/ca.crt --cert {CONF}/admin.crt --key {CONF}/admin.key -X {method} \
         -H 'Content-Type: application/json' ${{VDB_BODY:+-d \"$VDB_BODY\"}} 'https://127.0.0.1:9200/{path}' || {{ r=$?; exit $r; }}"), &[("VDB_BODY", body)]).await
}

pub async fn ready(c: &Cluster, m: &Member) -> Result<()> {
    let out = api(c, m, "GET", "_cluster/health", "").await?;
    let v: serde_json::Value = serde_json::from_str(&out)?;
    if v["number_of_nodes"].as_u64() < Some(c.members.len() as u64 / 2 + 1) || v["status"] == "red" {
        bail!("cụm chưa đủ node hoặc đang đỏ");
    }
    Ok(())
}

pub async fn apply_user(c: &Cluster, u: &DbUser, pw: &str) -> Result<()> {
    let m = c.members.first().context("cụm không có node")?;
    let body = json!({"password": pw, "opendistro_security_roles": [format!("vdb_{}", u.access)]}).to_string();
    let path = format!("_plugins/_security/api/internalusers/{}", u.name);
    // Chỉ mục bảo mật có thể khởi tạo chậm hơn cổng HTTP vài giây.
    let mut last = Ok(());
    for _ in 0..30 {
        match api(c, m, "PUT", &path, &body).await {
            Ok(_) => return Ok(()),
            Err(e) => last = Err(e),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    last
}
pub async fn drop_user(c: &Cluster, n: &str) -> Result<()> {
    let m = c.members.first().context("cụm không có node")?;
    api(c, m, "DELETE", &format!("_plugins/_security/api/internalusers/{n}"), "").await.map(drop)
}
