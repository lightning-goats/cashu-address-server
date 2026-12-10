import qrcode from "../../web/vendor/qrcode.js";
import jsQR from "../../web/vendor/jsQR.js";

export function drawQr(canvas, text) {
    const code = qrcode(0, text.length > 2000 ? "L" : "M");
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
        return qrReader()(image, image.width, image.height, 1400);
    } finally {
        image.close();
    }
}

function qrReader() {
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d", {willReadFrequently:true});
    return (source, width, height, limit) => {
        const scale = Math.min(1, limit / Math.max(width, height));
        canvas.width = Math.max(1, Math.floor(width * scale));
        canvas.height = Math.max(1, Math.floor(height * scale));
        context.drawImage(source, 0, 0, canvas.width, canvas.height);
        const pixels = context.getImageData(0, 0, canvas.width, canvas.height);
        return jsQR(pixels.data, pixels.width, pixels.height)?.data;
    };
}

export async function scanCamera(video, signal, onFrame) {
    if (!navigator.mediaDevices?.getUserMedia) throw new Error("Camera unavailable");
    const stream = await navigator.mediaDevices.getUserMedia({audio:false, video:{
        facingMode:{ideal:"environment"}, width:{ideal:1280}, height:{ideal:720},
    }});
    let timer;
    function stop() {
        clearTimeout(timer);
        for (const track of stream.getTracks()) track.stop();
        if (video.srcObject === stream) video.srcObject = null;
    }
    if (signal.aborted) {
        stop();
        return;
    }
    signal.addEventListener("abort", stop, {once:true});
    try {
        video.srcObject = stream;
        await video.play();
    } catch (error) {
        stop();
        throw error;
    }
    const read = qrReader();
    function scan() {
        if (signal.aborted) return;
        if (video.readyState >= 2 && video.videoWidth && video.videoHeight) {
            const result = read(video, video.videoWidth, video.videoHeight, 960);
            if (result) onFrame(result);
        }
        if (!signal.aborted) timer = setTimeout(scan, 150);
    }
    scan();
}
