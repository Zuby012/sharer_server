-- Add migration script here
-- Links a session to the device it was created on. Used so that revoking a
-- device also revokes every session opened on it.
--
-- No FK to devices: at login time the device may not be registered yet
-- (the client generates the device_id first, logs in with it, then calls
-- POST /api/devices to register the public key). A NULL device_id means
-- the session is not linked to any device and cannot be revoked by
-- device revocation.
ALTER TABLE sessions ADD COLUMN device_id UUID;

CREATE INDEX sessions_device_id_idx
    ON sessions (device_id) WHERE device_id IS NOT NULL;