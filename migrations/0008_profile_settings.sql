CREATE TABLE public_profile (
    owner bytea NOT NULL REFERENCES account (pubkey),
    domain text NOT NULL CHECK (length(domain) BETWEEN 1 AND 253),
    visible boolean NOT NULL,
    publish_nip05 boolean NOT NULL,
    display_name text NOT NULL CHECK (octet_length(display_name) <= 120),
    about text NOT NULL CHECK (octet_length(about) <= 1000),
    website text NOT NULL CHECK (octet_length(website) <= 512),
    PRIMARY KEY (owner, domain)
);
