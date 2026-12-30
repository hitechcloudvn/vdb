-- Cảnh báo
CREATE TABLE alert_channels (
  id uuid PRIMARY KEY,
  project_id uuid NOT NULL REFERENCES projects ON DELETE CASCADE,
  kind text NOT NULL CHECK (kind IN ('webhook','telegram')),
  name text NOT NULL,
  -- JSON đã mã hoá: webhook {url, secret}, telegram {token, chat_id}
  target text NOT NULL,
  last_error text,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE alert_rules (
  id uuid PRIMARY KEY,
  project_id uuid NOT NULL REFERENCES projects ON DELETE CASCADE,
  -- NULL: mọi instance trong project
  instance_id uuid REFERENCES instances ON DELETE CASCADE,
  metric text NOT NULL CHECK (metric IN ('cpu','memory','disk','lag','connections','down','backup')),
  threshold double precision NOT NULL DEFAULT 0 CHECK (threshold >= 0),
  for_minutes int NOT NULL DEFAULT 5 CHECK (for_minutes BETWEEN 1 AND 60),
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE alerts (
  id uuid PRIMARY KEY,
  rule_id uuid NOT NULL REFERENCES alert_rules ON DELETE CASCADE,
  instance_id uuid NOT NULL REFERENCES instances ON DELETE CASCADE,
  value double precision NOT NULL,
  opened_at timestamptz NOT NULL DEFAULT now(),
  closed_at timestamptz
);
CREATE UNIQUE INDEX one_open_alert ON alerts (rule_id, instance_id) WHERE closed_at IS NULL;
CREATE TABLE alert_deliveries (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  channel_id uuid NOT NULL REFERENCES alert_channels ON DELETE CASCADE,
  body jsonb NOT NULL,
  attempts int NOT NULL DEFAULT 0,
  next_at timestamptz NOT NULL DEFAULT now()
);

-- Mã giảm giá cho hoá đơn đầu tiên
CREATE TABLE coupons (
  code text PRIMARY KEY CHECK (code ~ '^[A-Z0-9-]{3,32}$'),
  percent int NOT NULL CHECK (percent BETWEEN 1 AND 100),
  max_uses int CHECK (max_uses > 0),
  used int NOT NULL DEFAULT 0,
  -- NULL: mọi engine
  engine text,
  expires_at timestamptz,
  enabled boolean NOT NULL DEFAULT true,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (max_uses IS NULL OR used <= max_uses)
);
-- Mỗi project dùng một mã một lần.
CREATE TABLE coupon_uses (
  code text NOT NULL REFERENCES coupons ON DELETE CASCADE,
  project_id uuid NOT NULL REFERENCES projects ON DELETE CASCADE,
  instance_id uuid NOT NULL,
  at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (code, project_id)
);
ALTER TABLE invoices ADD COLUMN discount_vnd bigint NOT NULL DEFAULT 0;

INSERT INTO engine_versions (engine, version, image, enabled, is_default, note) VALUES
  ('valkey','9.0','valkey/valkey:9.0-alpine',true,false,'') ON CONFLICT DO NOTHING;
