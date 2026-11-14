-- Only an explicit worker invocation arms recurring collection.
ALTER TABLE source_state ADD COLUMN scheduled boolean NOT NULL DEFAULT false;
