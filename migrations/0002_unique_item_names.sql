-- One active item per name, ignoring case. Under the naming conventions two
-- active items with the same name are the same thing recorded twice, and a
-- retried create_item mustn't make a duplicate. Archived items don't count,
-- so an old name can be reused.
CREATE UNIQUE INDEX item_name_active ON item (name COLLATE NOCASE) WHERE archived_at IS NULL;
