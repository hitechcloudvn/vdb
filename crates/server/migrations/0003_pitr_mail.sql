-- Khôi phục PostgreSQL về thời điểm bất kỳ
ALTER TABLE instances ADD COLUMN pitr_enabled boolean NOT NULL DEFAULT false;
-- Mọi giao dịch trước mốc này đã nằm trong kho.
ALTER TABLE instances ADD COLUMN pitr_until timestamptz;
ALTER TABLE instances ADD COLUMN pitr_error text;
-- Instance được dựng từ kho của instance nguồn, tại thời điểm này.
ALTER TABLE instances ADD COLUMN pitr_source uuid REFERENCES instances;
ALTER TABLE instances ADD COLUMN pitr_time timestamptz;
CREATE TABLE pitr_bases (
  id uuid PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES instances,
  -- Vị trí WAL lúc bắt đầu, bỏ phần timeline
  wal_seq text NOT NULL,
  -- Giờ của node khi chụp xong: khôi phục được từ đây trở đi
  at timestamptz NOT NULL,
  size_bytes bigint NOT NULL
);
CREATE INDEX ON pitr_bases (instance_id, at);
CREATE TABLE pitr_wal (
  instance_id uuid NOT NULL REFERENCES instances,
  name text NOT NULL,
  -- NULL với file lịch sử timeline
  wal_seq text,
  size_bytes bigint NOT NULL,
  -- Có đủ các file tới mốc này thì phát lại được tới mốc này
  covers timestamptz,
  PRIMARY KEY (instance_id, name)
);

-- Thư chờ gửi
CREATE TABLE mails (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  recipient text NOT NULL,
  subject text NOT NULL,
  body text NOT NULL,
  attempts int NOT NULL DEFAULT 0,
  next_at timestamptz NOT NULL DEFAULT now(),
  created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE alert_channels DROP CONSTRAINT alert_channels_kind_check;
ALTER TABLE alert_channels ADD CHECK (kind IN ('webhook','telegram','email'));
ALTER TABLE invoices ADD COLUMN mailed_at timestamptz, ADD COLUMN reminded_at timestamptz;

ALTER TABLE instances ADD COLUMN tags text[] NOT NULL DEFAULT '{}';

-- Thông báo bảo trì, sự cố cho mọi khách
CREATE TABLE announcements (
  id uuid PRIMARY KEY,
  level text NOT NULL CHECK (level IN ('info','warning')),
  title text NOT NULL,
  body text NOT NULL DEFAULT '',
  starts_at timestamptz NOT NULL DEFAULT now(),
  ends_at timestamptz NOT NULL CHECK (ends_at > starts_at),
  created_at timestamptz NOT NULL DEFAULT now()
);
