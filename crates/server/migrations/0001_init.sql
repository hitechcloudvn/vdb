CREATE TABLE settings (key text PRIMARY KEY, value text NOT NULL);

CREATE TABLE users (
  id uuid PRIMARY KEY,
  realm text NOT NULL CHECK (realm IN ('client','staff')),
  subject text NOT NULL,
  email text NOT NULL,
  name text NOT NULL DEFAULT '',
  staff_role text CHECK (staff_role IN ('admin','viewer')),
  disabled boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(),
  last_login_at timestamptz,
  UNIQUE (realm, subject)
);

CREATE TABLE sessions (
  token_hash bytea PRIMARY KEY,
  user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
  expires_at timestamptz NOT NULL
);

-- Mã một lần trả về ứng dụng cài trên máy sau khi đăng nhập bằng trình duyệt.
CREATE TABLE app_codes (
  code_hash bytea PRIMARY KEY,
  challenge text NOT NULL,
  user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
  expires_at timestamptz NOT NULL
);

CREATE TABLE projects (
  id uuid PRIMARY KEY,
  name text NOT NULL,
  quota_instances int NOT NULL DEFAULT 10,
  billing_ref text,
  created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE project_members (
  project_id uuid NOT NULL REFERENCES projects ON DELETE CASCADE,
  user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
  role text NOT NULL CHECK (role IN ('owner','operator','viewer')),
  PRIMARY KEY (project_id, user_id)
);

CREATE TABLE project_invites (
  project_id uuid NOT NULL REFERENCES projects ON DELETE CASCADE,
  email text NOT NULL,
  role text NOT NULL CHECK (role IN ('owner','operator','viewer')),
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (project_id, email)
);

CREATE TABLE api_tokens (
  id uuid PRIMARY KEY,
  project_id uuid NOT NULL REFERENCES projects ON DELETE CASCADE,
  user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
  name text NOT NULL,
  role text NOT NULL CHECK (role IN ('operator','viewer')),
  prefix text NOT NULL,
  token_hash bytea NOT NULL UNIQUE,
  created_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz,
  last_used_at timestamptz
);

CREATE TABLE regions (
  id text PRIMARY KEY,
  name text NOT NULL,
  public_host text NOT NULL,
  port_min int NOT NULL DEFAULT 20000,
  port_max int NOT NULL DEFAULT 29999,
  enabled boolean NOT NULL DEFAULT false
);

CREATE TABLE nodes (
  id uuid PRIMARY KEY,
  name text NOT NULL UNIQUE,
  region_id text NOT NULL REFERENCES regions,
  endpoint text NOT NULL,
  address text NOT NULL,
  vcpu int NOT NULL,
  ram_mb int NOT NULL,
  disk_gb int NOT NULL,
  port_min int NOT NULL DEFAULT 31000,
  port_max int NOT NULL DEFAULT 39999,
  volume_quota boolean NOT NULL DEFAULT false,
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','draining')),
  healthy boolean NOT NULL DEFAULT false,
  last_error text,
  last_seen_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE engine_versions (
  engine text NOT NULL,
  version text NOT NULL,
  image text NOT NULL,
  enabled boolean NOT NULL DEFAULT true,
  is_default boolean NOT NULL DEFAULT false,
  note text NOT NULL DEFAULT '',
  PRIMARY KEY (engine, version)
);

CREATE TABLE plans (
  id text PRIMARY KEY,
  engine text NOT NULL,
  name text NOT NULL,
  flavor text NOT NULL DEFAULT '',
  description text NOT NULL DEFAULT '',
  vcpu int NOT NULL CHECK (vcpu > 0),
  ram_mb int NOT NULL CHECK (ram_mb >= 256),
  storage_gb int NOT NULL CHECK (storage_gb >= 0),
  backup_gb int NOT NULL CHECK (backup_gb >= 0),
  price_vnd bigint NOT NULL CHECK (price_vnd >= 0),
  recommended boolean NOT NULL DEFAULT false,
  enabled boolean NOT NULL DEFAULT true
);

CREATE TABLE instances (
  id uuid PRIMARY KEY,
  project_id uuid NOT NULL REFERENCES projects,
  name text NOT NULL,
  engine text NOT NULL,
  version text NOT NULL,
  plan_id text NOT NULL REFERENCES plans,
  region_id text NOT NULL REFERENCES regions,
  node_count int NOT NULL,
  state text NOT NULL,
  state_reason text,
  params jsonb NOT NULL DEFAULT '{}',
  allowed_cidrs text[] NOT NULL DEFAULT '{}',
  sys_secret text NOT NULL,
  deletion_protection boolean NOT NULL DEFAULT false,
  backup_enabled boolean NOT NULL DEFAULT false,
  backup_hour int NOT NULL DEFAULT 19 CHECK (backup_hour BETWEEN 0 AND 23),
  backup_retention_days int NOT NULL DEFAULT 7 CHECK (backup_retention_days BETWEEN 1 AND 90),
  price_vnd bigint NOT NULL,
  cycle_months int NOT NULL DEFAULT 1,
  period_end timestamptz,
  restore_backup_id uuid,
  created_at timestamptz NOT NULL DEFAULT now(),
  deleted_at timestamptz
);
CREATE INDEX ON instances (project_id) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX instances_name ON instances (project_id, name) WHERE deleted_at IS NULL;

-- Một container engine trên một node.
CREATE TABLE members (
  id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES instances ON DELETE CASCADE,
  ordinal int NOT NULL,
  role text NOT NULL CHECK (role IN ('primary','replica','node')),
  node_id uuid NOT NULL REFERENCES nodes,
  -- pending: chưa có dữ liệu; ready: đã khởi tạo xong
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','ready')),
  vcpu int NOT NULL,
  ram_mb int NOT NULL,
  storage_gb int NOT NULL,
  healthy boolean NOT NULL DEFAULT false,
  failures int NOT NULL DEFAULT 0,
  lag_seconds double precision,
  UNIQUE (instance_id, ordinal)
);
CREATE UNIQUE INDEX one_primary ON members (instance_id) WHERE role = 'primary';

CREATE TABLE member_ports (
  node_id uuid NOT NULL REFERENCES nodes,
  port int NOT NULL,
  member_id uuid NOT NULL REFERENCES members ON DELETE CASCADE,
  name text NOT NULL,
  PRIMARY KEY (node_id, port),
  UNIQUE (member_id, name)
);

-- Địa chỉ khách kết nối, do gateway phục vụ.
CREATE TABLE endpoints (
  id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES instances ON DELETE CASCADE,
  region_id text NOT NULL REFERENCES regions,
  -- rw: primary; ro: các replica; node: đúng một member (Kafka); any: mọi member (OpenSearch)
  kind text NOT NULL CHECK (kind IN ('rw','ro','node','any')),
  ordinal int NOT NULL DEFAULT 0,
  public_port int NOT NULL,
  active_connections int NOT NULL DEFAULT 0,
  UNIQUE (region_id, public_port),
  UNIQUE (instance_id, kind, ordinal)
);

CREATE TABLE db_databases (
  instance_id uuid NOT NULL REFERENCES instances ON DELETE CASCADE,
  name text NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (instance_id, name)
);

CREATE TABLE db_users (
  instance_id uuid NOT NULL REFERENCES instances ON DELETE CASCADE,
  name text NOT NULL,
  secret text NOT NULL,
  is_primary boolean NOT NULL DEFAULT false,
  -- admin | readwrite | readonly
  access text NOT NULL DEFAULT 'readwrite',
  databases text[] NOT NULL DEFAULT '{}',
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (instance_id, name)
);

CREATE TABLE backups (
  id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES instances,
  project_id uuid NOT NULL REFERENCES projects,
  engine text NOT NULL,
  version text NOT NULL,
  kind text NOT NULL CHECK (kind IN ('manual','scheduled')),
  state text NOT NULL CHECK (state IN ('running','completed','failed','deleting')),
  objects text[] NOT NULL DEFAULT '{}',
  databases text[] NOT NULL DEFAULT '{}',
  size_bytes bigint NOT NULL DEFAULT 0,
  error text,
  created_at timestamptz NOT NULL DEFAULT now(),
  completed_at timestamptz,
  expires_at timestamptz
);
CREATE INDEX ON backups (instance_id, created_at DESC);

CREATE TABLE operations (
  id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES instances ON DELETE CASCADE,
  kind text NOT NULL,
  payload jsonb NOT NULL DEFAULT '{}',
  status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','running','succeeded','failed')),
  step text NOT NULL DEFAULT '',
  error text,
  attempts int NOT NULL DEFAULT 0,
  run_after timestamptz NOT NULL DEFAULT now(),
  lease_until timestamptz,
  worker text,
  actor text NOT NULL DEFAULT 'system',
  created_at timestamptz NOT NULL DEFAULT now(),
  finished_at timestamptz
);
CREATE INDEX ON operations (instance_id, created_at DESC);
-- Mỗi instance chỉ có một thao tác chờ hoặc đang chạy.
CREATE UNIQUE INDEX one_open_operation ON operations (instance_id) WHERE status IN ('queued','running');

CREATE TABLE metrics (
  member_id uuid NOT NULL REFERENCES members ON DELETE CASCADE,
  at timestamptz NOT NULL DEFAULT now(),
  cpu_percent real NOT NULL,
  mem_bytes bigint NOT NULL,
  disk_bytes bigint,
  net_rx bigint NOT NULL,
  net_tx bigint NOT NULL,
  PRIMARY KEY (member_id, at)
);

CREATE TABLE invoices (
  id uuid PRIMARY KEY,
  number bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
  project_id uuid NOT NULL REFERENCES projects,
  instance_id uuid NOT NULL REFERENCES instances,
  kind text NOT NULL CHECK (kind IN ('new','renewal','change')),
  description text NOT NULL,
  subtotal_vnd bigint NOT NULL,
  vat_vnd bigint NOT NULL,
  total_vnd bigint NOT NULL,
  status text NOT NULL DEFAULT 'unpaid' CHECK (status IN ('unpaid','paid','void')),
  period_start timestamptz NOT NULL,
  period_end timestamptz NOT NULL,
  due_at timestamptz NOT NULL,
  paid_at timestamptz,
  payment_ref text,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ON invoices (project_id, created_at DESC);
CREATE UNIQUE INDEX one_renewal ON invoices (instance_id, period_start) WHERE kind = 'renewal' AND status <> 'void';

CREATE TABLE audit_log (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  at timestamptz NOT NULL DEFAULT now(),
  actor text NOT NULL,
  action text NOT NULL,
  project_id uuid,
  instance_id uuid,
  detail jsonb NOT NULL DEFAULT '{}'
);
CREATE INDEX ON audit_log (project_id, id DESC);

-- Vùng theo website; bật và đặt public_host khi vùng có node và gateway.
INSERT INTO regions (id, name, public_host) VALUES
  ('HCM-01','Hồ Chí Minh 01','hcm-01.vdb.invalid'),
  ('HCM-02','Hồ Chí Minh 02','hcm-02.vdb.invalid'),
  ('HCM-03','Hồ Chí Minh 03','hcm-03.vdb.invalid'),
  ('HAN-01','Hà Nội 01','han-01.vdb.invalid'),
  ('HAN-02','Hà Nội 02','han-02.vdb.invalid'),
  ('BKK-01','Bangkok 01','bkk-01.vdb.invalid');

INSERT INTO engine_versions (engine, version, image, enabled, is_default, note) VALUES
  ('vcas','1.6.22','memcached:1.6.22-alpine',true,true,''),
  ('mariadb','11.4','mariadb:11.4',true,true,''),
  ('postgresql','17','pgvector/pgvector:pg17',true,true,''),
  ('postgresql','16','pgvector/pgvector:pg16',true,false,''),
  ('mysql','8.4','mysql:8.4',true,true,''),
  ('opensearch','2.19.1','opensearchproject/opensearch:2.19.1',true,true,''),
  ('kafka','4.1.1','apache/kafka:4.1.1',true,true,''),
  ('kafka','3.9.1','apache/kafka:3.9.1',true,false,''),
  ('redis','7.2','redis:7.2-alpine',true,true,'Bản BSD cuối cùng, Redis đã ngừng hỗ trợ từ 02/2026'),
  ('redis','8.2','redis:8.2-alpine',false,false,'AGPLv3/RSALv2/SSPLv1: bật sau khi pháp chế duyệt'),
  ('valkey','8.1','valkey/valkey:8.1-alpine',true,true,'');

-- Giá theo bảng giá công bố trên hitechcloud.vn, chưa gồm VAT. storage_gb là giả định, website không nêu.
INSERT INTO plans (id, engine, name, flavor, description, vcpu, ram_mb, storage_gb, backup_gb, price_vnd, recommended)
SELECT e || '-' || p.k, e, p.name, p.flavor, p.d, p.c, p.r, p.s, p.b, p.price, p.k = 'standard'
FROM unnest(ARRAY['postgresql','mysql','mariadb']) e, (VALUES
  ('starter','Starter','db.ins.s-general-1x2','Dev, test và ứng dụng mới',1,2048,20,5,420000),
  ('standard','Standard','db.ins.s1-standard-4x16','Web app và SaaS đang tăng trưởng',4,16384,100,100,2720000),
  ('performance','Performance','db.ins.s1-standard-8x32','Đọc ghi lớn, xử lý thời gian thực',8,32768,100,100,5440000),
  ('enterprise','Enterprise','db.ins.s1-highmem-16x128','Hệ thống trọng yếu cần nhiều bộ nhớ',16,131072,150,150,19200000)
) p(k,name,flavor,d,c,r,s,b,price)
UNION ALL
SELECT e || '-' || p.k, e, p.name, p.flavor, p.d, p.c, p.r, p.s, p.b, p.price, p.k = 'standard'
FROM unnest(ARRAY['redis','valkey']) e, (VALUES
  ('starter','Starter','db.ins.cus.v2.small2x2.b100','Dev, test và cache nhỏ',2,2048,100,5,580000),
  ('standard','Standard','db.ins.cus.v2.small2x4.b100','Production nhỏ, web đang tăng trưởng',2,4096,100,50,840000),
  ('performance','Performance','db.ins.cus.v2.medium4x8.b100','Cache, session, Pub/Sub lưu lượng cao',4,8192,100,20,1680000),
  ('enterprise','Enterprise','db.ins.cus.v2.large16x32.b100','Hệ thống trọng yếu, độ trễ thấp',16,32768,100,55,6720000)
) p(k,name,flavor,d,c,r,s,b,price)
UNION ALL
SELECT e || '-' || p.k, e, p.name, e || '.cluster.' || p.k || '.' || p.c || 'c' || p.r/1024 || 'g', p.d, p.c, p.r, p.s, 0, p.price, p.k = 'standard'
FROM unnest(ARRAY['opensearch','kafka']) e, (VALUES
  ('starter','Starter','Dev và thử nghiệm quy mô nhỏ',2,4096,50,716940),
  ('standard','Standard','Production nhỏ',4,16384,100,2244280),
  ('performance','Performance','Lưu lượng cao, dữ liệu tăng nhanh',8,16384,200,2867760),
  ('enterprise','Enterprise','Hệ thống trọng yếu, độ trễ thấp',8,32768,500,4488560)
) p(k,name,d,c,r,s,price)
UNION ALL SELECT * FROM (VALUES
  ('vcas-basic','vcas','Basic','','Website, ứng dụng nhỏ, thử nghiệm',2,4096,0,0,750000,false),
  ('vcas-standard','vcas','Standard','','Thương mại điện tử, API, session',2,8192,0,0,1350000,true),
  ('vcas-team','vcas','Team','','Microservices và dashboard',4,16384,0,0,2500000,false),
  ('vcas-business','vcas','Business','','Lưu lượng cao, cần nhiều bộ nhớ',4,32768,0,0,4500000,false)
) v;
