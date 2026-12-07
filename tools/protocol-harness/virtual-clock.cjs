"use strict";

// Preloaded only in the disposable wrapper process before it creates a signed event.
const timestamp = Number(process.env.CAS_FIXTURE_EPOCH_SECONDS);
if (!Number.isSafeInteger(timestamp) || timestamp <= 0) throw new Error("invalid fixture clock");
Date.now = () => timestamp * 1000;
