import {getDecodedToken} from "@cashu/cashu-ts";
import {secp256k1} from "@noble/curves/secp256k1.js";
import {hex} from "@scure/base";
import {createVault, unlockVault} from "../src/vault.js";
import {balance, importToken, newWallet, openMint} from "../src/wallet.js";
import {reviewCashuSend, confirmCashuSend, recoverCashuSend, readCashuHandoff} from "../src/cashu-send.js";

let session;
let config;
let review;

async function decoded(token) {
    const wallet = await openMint(config.mint);
    return {wallet, token:getDecodedToken(token, wallet.keyChain.getKeysets())};
}

globalThis.fixtureWallet = {
    async open(owner, passphrase, create, proofs = []) {
        config = {owner, mint:location.origin, relay:"wss://relay.example.com"};
        session = create ? await createVault(config, passphrase, {...newWallet(), proofs})
            : await unlockVault(config, passphrase);
    },
    async recipient() {
        const {state} = await session.read();
        return {mint:config.mint, spendingKey:hex.encode(secp256k1.getPublicKey(hex.decode(state.spending), true))};
    },
    async review(amount, recipient) {
        review = await reviewCashuSend(session, config, amount, recipient);
        return {amount:review.pending.amount, fee:review.pending.fees};
    },
    confirm: () => confirmCashuSend(session, config, review),
    recover: () => recoverCashuSend(session, config),
    handoff: id => readCashuHandoff(session, config, id),
    import: token => importToken(session, config, token),
    async snapshot() {
        const {box,state} = await session.read();
        return {balance:balance(state), revision:box.revision, pending:state.pending?.kind ?? null,
            handoffs:(state.outbox ?? []).length};
    },
    async inspect(token) {
        const {wallet,token:payload} = await decoded(token);
        const states = await wallet.checkProofsStates(payload.proofs);
        return {mint:payload.mint, face:payload.proofs.reduce((n,proof)=>n+proof.amount,0),
            secrets:payload.proofs.map(proof=>proof.secret), states:states.map(item=>item.state)};
    },
    async tryWrongWitness(token) {
        const {wallet,token:payload} = await decoded(token);
        const {state} = await session.read();
        const plan = await wallet.prepareSwapToReceive(payload, {requireDleq:true});
        plan.inputs = wallet.signP2PKProofs(plan.inputs, state.spending, plan.keepOutputs);
        await wallet.completeSwap(plan);
    },
};
