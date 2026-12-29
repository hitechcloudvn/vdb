//! Kafka KRaft: mỗi node vừa là broker vừa là controller. Kênh nội bộ dùng mTLS, client dùng SASL/SCRAM trên TLS.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Serialize;

const UID: u64 = 1000;
const BIN: &str = "/opt/kafka/bin";
const ADMIN: &str = "--bootstrap-server 127.0.0.1:9094 --command-config /vdb/admin.properties";

pub fn spec(c: &Cluster, m: &Member) -> Result<ContainerSpec> {
    let mut s = c.base_spec(m)?;
    let leaf = c.leaf(m)?;
    let n = c.members.len();
    let voters = c.members.iter()
        .map(|x| Ok(format!("{}@{}:{}", x.ordinal, c.host(x)?.address, c.port(x, "controller")?)))
        .collect::<Result<Vec<_>>>()?.join(",");
    let rf = n.min(3);
    let isr = if n >= 3 { 2 } else { 1 };
    let ssl = "ssl.keystore.type=PEM\nssl.keystore.location=/vdb/keystore.pem\nssl.truststore.type=PEM\nssl.truststore.location=/vdb/ca.crt\n";
    let mut conf = format!(
        "process.roles=broker,controller\nnode.id={id}\ncontroller.quorum.voters={voters}\n\
         listeners=CLIENT://0.0.0.0:9092,CONTROLLER://0.0.0.0:9093,BROKER://0.0.0.0:9094\n\
         advertised.listeners=CLIENT://{ph}:{pp},BROKER://{addr}:{bp}\n\
         listener.security.protocol.map=CLIENT:SASL_SSL,CONTROLLER:SSL,BROKER:SSL\n\
         inter.broker.listener.name=BROKER\ncontroller.listener.names=CONTROLLER\n{ssl}\
         listener.name.broker.ssl.client.auth=required\nlistener.name.controller.ssl.client.auth=required\n\
         sasl.enabled.mechanisms=SCRAM-SHA-512\nlistener.name.client.sasl.enabled.mechanisms=SCRAM-SHA-512\n\
         listener.name.client.scram-sha-512.sasl.jaas.config=org.apache.kafka.common.security.scram.ScramLoginModule required;\n\
         authorizer.class.name=org.apache.kafka.metadata.authorizer.StandardAuthorizer\nsuper.users=User:CN={iid}\n\
         log.dirs=/var/lib/kafka/data/logs\ndefault.replication.factor={rf}\nmin.insync.replicas={isr}\n\
         offsets.topic.replication.factor={rf}\ntransaction.state.log.replication.factor={rf}\ntransaction.state.log.min.isr={isr}\n\
         share.coordinator.state.topic.replication.factor={rf}\nshare.coordinator.state.topic.min.isr={isr}\n\
         group.initial.rebalance.delay.ms=1000\n",
        id = m.ordinal, ph = c.public_host, pp = c.public_port("node", m.ordinal)?,
        addr = c.host(m)?.address, bp = c.port(m, "broker")?, iid = c.inst.id,
    );
    for (k, prop) in [("log_retention_hours", "log.retention.hours"), ("num_partitions", "num.partitions"),
        ("message_max_bytes", "message.max.bytes"), ("auto_create_topics_enable", "auto.create.topics.enable")] {
        if let Some(v) = c.param(k) {
            conf += &format!("{prop}={v}\n");
        }
    }
    if let Some(v) = c.param("message_max_bytes") {
        conf += &format!("replica.fetch.max.bytes={v}\n");
    }
    let cluster_id = URL_SAFE_NO_PAD.encode(c.inst.id.as_bytes());
    let heap = (m.ram_mb / 4).clamp(384, 6144);
    s.entrypoint = Some(vec![]);
    s.cmd = vec!["bash".into(), "/vdb/start.sh".into()];
    s.env = vec![format!("KAFKA_HEAP_OPTS=-Xms{heap}m -Xmx{heap}m"), "LOG_DIR=/tmp/kafka-logs".into()];
    s.data_path = Some("/var/lib/kafka/data");
    s.files = vec![
        file("/vdb/start.sh", format!("#!/bin/bash\nset -e\n{BIN}/kafka-storage.sh format --ignore-formatted -t {cluster_id} -c /vdb/server.properties\n\
              exec {BIN}/kafka-server-start.sh /vdb/server.properties\n"), 0o555, 0),
        file("/vdb/server.properties", conf, 0o400, UID),
        file("/vdb/admin.properties", format!("security.protocol=SSL\n{ssl}"), 0o400, UID),
        file("/vdb/keystore.pem", format!("{}{}", leaf.key, leaf.cert), 0o400, UID),
        file("/vdb/ca.crt", c.ca.cert_pem.clone(), 0o444, UID),
    ];
    Ok(s)
}

async fn run(c: &Cluster, m: &Member, script: &str, env: &[(&str, &str)]) -> Result<String> {
    // Công cụ dòng lệnh chỉ cần heap nhỏ, không dùng heap của broker.
    c.sh(m, &format!("export KAFKA_HEAP_OPTS=-Xmx256m\n{script}"), env).await
}

pub async fn ready(c: &Cluster, m: &Member) -> Result<()> {
    run(c, m, &format!("{BIN}/kafka-topics.sh {ADMIN} --list >/dev/null"), &[]).await.map(drop)
}

pub async fn apply_user(c: &Cluster, u: &DbUser, pw: &str) -> Result<()> {
    let n = &u.name;
    let acl = format!("{BIN}/kafka-acls.sh {ADMIN} --add --allow-principal User:{n}");
    let produce = format!("{acl} --operation Write --operation Describe --topic '*' && {acl} --operation Write --operation Describe --transactional-id '*'");
    let consume = format!("{acl} --operation Read --operation Describe --topic '*' && {acl} --operation Read --operation Describe --group '*'");
    let grants = match u.access.as_str() {
        "admin" => format!("{acl} --operation All --topic '*' && {acl} --operation All --group '*' && {acl} --operation All --transactional-id '*' && {acl} --operation Create --operation Describe --operation DescribeConfigs --cluster"),
        "readwrite" => format!("{produce} && {consume}"),
        "writeonly" => produce,
        _ => consume,
    };
    let script = format!(
        "{BIN}/kafka-configs.sh {ADMIN} --alter --entity-type users --entity-name {n} --add-config \"SCRAM-SHA-512=[password=$VDB_PW]\" && {grants}");
    run(c, first(c)?, &script, &[("VDB_PW", pw)]).await.map(drop)
}

pub async fn drop_user(c: &Cluster, n: &str) -> Result<()> {
    // kafka-acls chỉ gỡ đúng tổ hợp principal + operation, nên liệt kê mọi operation từng cấp.
    let ops = ["Read", "Write", "Describe", "DescribeConfigs", "Create", "All"];
    let ops: String = [("--topic '*'", &ops[..]), ("--group '*'", &["Read", "Describe", "All"]),
        ("--transactional-id '*'", &["Write", "Describe", "All"]), ("--cluster", &["Create", "Describe", "DescribeConfigs"])].iter()
        .map(|(r, ops)| format!("{BIN}/kafka-acls.sh {ADMIN} --remove --force --allow-principal User:{n} {} {r}\n",
            ops.iter().map(|o| format!("--operation {o}")).collect::<Vec<_>>().join(" "))).collect();
    run(c, first(c)?, &format!(
        "set -e\n{BIN}/kafka-configs.sh {ADMIN} --alter --entity-type users --entity-name {n} --delete-config SCRAM-SHA-512\n{ops}"), &[]).await.map(drop)
}

fn first(c: &Cluster) -> Result<&Member> {
    c.members.iter().find(|m| m.healthy).or(c.members.first()).context("cụm không có node")
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Topic {
    pub name: String,
    pub partitions: i32,
    pub replication: i32,
    pub configs: String,
}

fn parse(out: &str) -> Vec<Topic> {
    out.lines().filter(|l| l.starts_with("Topic: ")).filter_map(|l| {
        let get = |k: &str| l.split('\t').find_map(|f| f.trim().strip_prefix(k)).map(str::trim);
        Some(Topic {
            name: get("Topic: ")?.to_string(),
            partitions: get("PartitionCount: ")?.parse().ok()?,
            replication: get("ReplicationFactor: ")?.parse().ok()?,
            configs: get("Configs:").unwrap_or("").to_string(),
        })
    }).collect()
}

pub async fn topics(c: &Cluster) -> Result<Vec<Topic>> {
    Ok(parse(&run(c, first(c)?, &format!("{BIN}/kafka-topics.sh {ADMIN} --describe --exclude-internal"), &[]).await?))
}
pub async fn create_topic(c: &Cluster, name: &str, partitions: i32, retention_hours: i64) -> Result<()> {
    run(c, first(c)?, &format!(
        "{BIN}/kafka-topics.sh {ADMIN} --create --topic '{name}' --partitions {partitions} --replication-factor {} --config retention.ms={}",
        c.members.len().min(3), retention_hours * 3_600_000), &[]).await.map(drop)
}
pub async fn delete_topic(c: &Cluster, name: &str) -> Result<()> {
    // --topic là biểu thức chính quy: dấu chấm phải escape để không xoá nhầm topic khác.
    run(c, first(c)?, &format!("{BIN}/kafka-topics.sh {ADMIN} --delete --topic '{}'", name.replace('.', "\\.")), &[]).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_describe() {
        let out = "Topic: a.b\tTopicId: x\tPartitionCount: 3\tReplicationFactor: 1\tConfigs: retention.ms=3600000\n\tTopic: a.b\tPartition: 0\tLeader: 0\n";
        assert_eq!(parse(out), vec![Topic { name: "a.b".into(), partitions: 3, replication: 1, configs: "retention.ms=3600000".into() }]);
    }
}
