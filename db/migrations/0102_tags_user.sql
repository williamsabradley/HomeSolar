-- Unit 2: tags edited in the UI are flagged so registers.yaml re-seeding on startup does not
-- overwrite them. `enabled` is never touched by seeding regardless of this flag.
ALTER TABLE tags ADD COLUMN user_modified BOOLEAN NOT NULL DEFAULT FALSE;
