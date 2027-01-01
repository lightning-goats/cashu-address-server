import "fake-indexeddb/auto";
import assert from "node:assert/strict";
import {generateSecretKey, getPublicKey} from "nostr-tools/pure";
import {createVault, restoreVault, unlockVault} from "../../../src/vault.js";
import {newWallet} from "../../../src/wallet.js";
import {fixture} from "../fixture.mjs";
import {now,sharedSession} from "./account.mjs";

export async function lab(python, mode = "invoice", recipient = false) {
    const fixtureApi = fixture(python,mode);
    const {rpc} = fixtureApi;
    const config = {mint:recipient ? "https://recipient.invalid" : "https://mint.invalid", owner:getPublicKey(generateSecretKey()), multipleAccounts:true};
    const password = crypto.randomUUID();
    const wallet = {...fixtureApi, config, live:true, discard:null, errors:0,
        async reopen() {
            await rpc({op:"reopen"});
            this.session = sharedSession(await unlockVault(config,password),config);
        },
        async restore(box) {
            const bytes = new Blob([JSON.stringify(box)]);
            this.session = sharedSession(await restoreVault(config,password,bytes),config);
        },
        async state() { return (await this.session.read()).state; },
        snapshot: () => rpc({op:"snapshot"}),
    };
    wallet.http = async (url, {method,body}) => {
        assert(url instanceof URL);
        assert.equal(url.origin,config.mint);
        const reply = await rpc({op:"http",path:url.pathname,method,body:body && JSON.parse(body)});
        if (wallet.discard === url.pathname) {
            wallet.discard = null;
            throw new Error("disconnected after commit");
        }
        return Response.json(reply);
    };
    globalThis.fetch = wallet.http;
    const proofs = recipient ? [] : await rpc({op:"fund"});
    wallet.session = sharedSession(await createVault(config,password,{...newWallet(),proofs}),config);
    return wallet;
}

export function action(pair,method,params,channel="app") {
    return {id:pair.id,client:pair.client,channel,method,params,expires:now()+60,
        event:crypto.randomUUID(),live:() => true};
}

export async function otherWallet(first) {
    const config = {...first.config,owner:getPublicKey(generateSecretKey())};
    const passphrase = crypto.randomUUID();
    return {
        config, live:true, errors:0, rpc:first.rpc, snapshot:first.snapshot,
        session:sharedSession(await createVault(config,passphrase,newWallet()),config),
        async reopen() {
            await first.rpc({op:"reopen"});
            this.session = sharedSession(await unlockVault(config,passphrase),config);
        },
        async state() { return (await this.session.read()).state; },
    };
}
