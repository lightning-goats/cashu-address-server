import qrcode from "../../web/vendor/qrcode.js";
import jsQR from "../../web/vendor/jsQR.js";

export function drawQr(canvas, text) {
    const code = qrcode(0, "M");
    code.addData(text);
    code.make();
    const modules = code.getModuleCount();
    const unit = 5;
    canvas.width = canvas.height = (modules + 8) * unit;
    const context = canvas.getContext("2d");
    context.fillStyle = "#fff";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.fillStyle = "#000";
    for (let row = 0; row < modules; row++) {
        for (let column = 0; column < modules; column++) {
            if (code.isDark(row, column)) context.fillRect((column + 4) * unit, (row + 4) * unit, unit, unit);
        }
    }
}

export async function readQr(file) {
    if (file.size > 12 * 1024 * 1024) throw new Error("Image exceeds 12 MiB.");
    const image = await createImageBitmap(file);
    try {
        const canvas = document.createElement("canvas");
        const scale = Math.min(1, 1400 / Math.max(image.width, image.height));
        canvas.width = Math.max(1, Math.floor(image.width * scale));
        canvas.height = Math.max(1, Math.floor(image.height * scale));
        const context = canvas.getContext("2d", {willReadFrequently:true});
        context.drawImage(image, 0, 0, canvas.width, canvas.height);
        const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
        return jsQR(pixels.data, pixels.width, pixels.height)?.data;
    } finally {
        image.close();
    }
}
