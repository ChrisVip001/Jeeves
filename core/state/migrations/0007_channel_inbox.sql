CREATE TABLE channel_incoming (
    account TEXT NOT NULL,
    id TEXT NOT NULL,
    parts INTEGER NOT NULL CHECK (parts > 0),
    done INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(account,id)
);
CREATE INDEX pending_channel_incoming ON channel_incoming(account,id) WHERE done=0;
CREATE TABLE channel_fragments (
    account TEXT NOT NULL,
    id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq >= 0),
    body BLOB NOT NULL,
    PRIMARY KEY(account,id,seq),
    FOREIGN KEY(account,id) REFERENCES channel_incoming(account,id)
);
