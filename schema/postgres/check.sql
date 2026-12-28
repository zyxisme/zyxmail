-- Run only in a disposable database after 0001_initial.sql. Never emit fixture rows.
BEGIN;
SET LOCAL search_path = mail, pg_catalog;
DO $$
DECLARE
    owner_id bigint;
    folder_id bigint;
    other_id bigint;
    object_id bigint;
    op uuid := gen_random_uuid();
    digest_bytes bytea := uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid());
    current_fence uuid := gen_random_uuid();
    next_fence uuid := gen_random_uuid();
BEGIN
    INSERT INTO accounts(display_name, password_hash, auth_version, quota_bytes, uid_validity)
        VALUES (gen_random_uuid(), gen_random_uuid(), gen_random_uuid(), 1, 1)
        RETURNING id INTO owner_id;
    INSERT INTO accounts(display_name, password_hash, auth_version, quota_bytes, uid_validity)
        VALUES (gen_random_uuid(), gen_random_uuid(), gen_random_uuid(), 1, 1)
        RETURNING id INTO other_id;
    INSERT INTO account_names VALUES (op::text, owner_id, true);
    BEGIN
        INSERT INTO account_names VALUES (op::text, other_id, false);
        RAISE EXCEPTION 'name collision permitted';
    EXCEPTION WHEN unique_violation THEN NULL;
    END;
    BEGIN
        UPDATE accounts SET used_bytes = quota_bytes + 1 WHERE id = owner_id;
        RAISE EXCEPTION 'quota exceeded';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    INSERT INTO mailboxes(account_id, name) VALUES (owner_id, gen_random_uuid())
        RETURNING id INTO folder_id;
    INSERT INTO message_blobs(object_key, digest, size_bytes)
        VALUES (gen_random_uuid(), digest_bytes, 1) RETURNING id INTO object_id;
    BEGIN
        INSERT INTO mailbox_messages(account_id, mailbox_id, uid, modseq, flags, received_at, metadata, blob_id)
            VALUES (owner_id, folder_id, 1, 1, 0, now(), jsonb_build_object(), object_id);
        RAISE EXCEPTION 'staged reference permitted';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    UPDATE message_blobs SET state = 'committed' WHERE id = object_id;
    BEGIN
        INSERT INTO mailbox_messages(account_id, mailbox_id, uid, modseq, flags, received_at, metadata, blob_id)
            VALUES (other_id, folder_id, 1, 1, 0, now(), jsonb_build_object(), object_id);
        RAISE EXCEPTION 'wrong mailbox owner';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    INSERT INTO mailbox_messages(account_id, mailbox_id, uid, modseq, flags, received_at, metadata, blob_id)
        VALUES (owner_id, folder_id, 1, 1, 0, now(), jsonb_build_object(), object_id);
    BEGIN
        INSERT INTO mailbox_messages(account_id, mailbox_id, uid, modseq, flags, received_at, metadata, blob_id)
            VALUES (owner_id, folder_id, 1, 2, 0, now(), jsonb_build_object(), object_id);
        RAISE EXCEPTION 'duplicate UID permitted';
    EXCEPTION WHEN unique_violation THEN NULL;
    END;
    BEGIN
        UPDATE message_blobs SET state = 'deleting' WHERE id = object_id;
        RAISE EXCEPTION 'referenced object deleted';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    INSERT INTO deliveries (id, request_digest, queued_count) VALUES (op, digest_bytes, 1);
    INSERT INTO delivery_jobs(id, delivery_id, account_id, sender, recipient, blob_id, next_at)
        VALUES (gen_random_uuid(), op, owner_id, gen_random_uuid(), gen_random_uuid(), object_id, now());
    BEGIN
        UPDATE delivery_jobs SET fence = current_fence WHERE delivery_id = op;
        RAISE EXCEPTION 'partial lease permitted';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    UPDATE delivery_jobs SET fence = current_fence, lease_until = now() - interval '1 second'
        WHERE delivery_id = op;
    UPDATE delivery_jobs SET fence = next_fence, lease_until = now() + interval '1 minute'
        WHERE delivery_id = op AND lease_until <= now();
    IF NOT FOUND THEN RAISE EXCEPTION 'takeover failed'; END IF;
    DELETE FROM delivery_jobs WHERE delivery_id = op AND fence = current_fence;
    IF FOUND THEN RAISE EXCEPTION 'stale outcome accepted'; END IF;
    DELETE FROM mailbox_messages WHERE account_id = owner_id;
    BEGIN
        DELETE FROM message_blobs WHERE id = object_id;
        RAISE EXCEPTION 'queued object deleted';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    DELETE FROM delivery_jobs WHERE delivery_id = op AND fence = next_fence;
    DELETE FROM message_blobs WHERE id = object_id;
    IF NOT FOUND THEN RAISE EXCEPTION 'cleanup failed'; END IF;
END
$$;
ROLLBACK;
