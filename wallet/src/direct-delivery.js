import {directGift, sendDirectGift} from "./direct-cashu.js";
import {withWalletWriter} from "./vault.js";

export async function deliverDirectCashu(session, config, id) {
    const event = await withWalletWriter(async () => {
        const {box, state} = await session.read();
        if (state.restoreCheck) throw new Error("Check the restored wallet first.");
        const handoff = state.outbox?.find(item => item.id === id && item.direct);
        if (!handoff) throw new Error("No direct transfer is available.");
        if (handoff.gift) return handoff.gift;
        const gift = directGift(handoff.direct, config.mint, handoff.proofs);
        await session.commit(box, {...state, outbox: state.outbox.map(item =>
            item.id === id ? {...item, gift} : item)});
        return gift;
    });

    await sendDirectGift(event, config.deliveryRelay);
    await withWalletWriter(async () => {
        const {box, state} = await session.read();
        const handoff = state.outbox?.find(item => item.id === id && item.gift?.id === event.id);
        if (!handoff || handoff.delivered) return;
        await session.commit(box, {...state, outbox: state.outbox.map(item =>
            item.id === id ? {...item, delivered: true} : item)});
    });
}
