// Add small noise to canvas and audio results, which sites use to recognize a computer.
// start.sh fills in new random salts each time the browser container starts.
(() => {
    const canvasSalt = __CANVAS_SALT__;
    const noisify = (data) => {
        for (let i = 0; i < data.length; i += 4) {
            data[i]     = Math.min(255, data[i]     + (canvasSalt * (i % 3)));
            data[i + 1] = Math.min(255, data[i + 1] + (canvasSalt * ((i + 1) % 3)));
            data[i + 2] = Math.min(255, data[i + 2] + (canvasSalt * ((i + 2) % 3)));
        }
        return data;
    };
    const origToDataURL = HTMLCanvasElement.prototype.toDataURL;
    HTMLCanvasElement.prototype.toDataURL = function(...args) {
        const ctx = this.getContext('2d');
        if (ctx && this.width && this.height) {
            try {
                const img = ctx.getImageData(0, 0, this.width, this.height);
                noisify(img.data);
                ctx.putImageData(img, 0, 0);
            } catch (e) {}
        }
        return origToDataURL.apply(this, args);
    };
    const origGetImageData = CanvasRenderingContext2D.prototype.getImageData;
    CanvasRenderingContext2D.prototype.getImageData = function(...args) {
        const result = origGetImageData.apply(this, args);
        noisify(result.data);
        return result;
    };

    const audioSalt = __AUDIO_SALT__;
    const origGetChannelData = AudioBuffer.prototype.getChannelData;
    AudioBuffer.prototype.getChannelData = function(...args) {
        const data = origGetChannelData.apply(this, args);
        for (let i = 0; i < data.length; i += 100) {
            data[i] = data[i] + audioSalt;
        }
        return data;
    };
})();
