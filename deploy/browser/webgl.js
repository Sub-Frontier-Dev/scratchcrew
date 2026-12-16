// Report a fixed Intel card to web pages through WebGL (graphics inside web pages).
(() => {
    const patchWebGL = (ctx) => {
        if (!ctx) return;
        const orig = ctx.prototype.getParameter;
        ctx.prototype.getParameter = function(param) {
            if (param === 37446 || param === 7937) return 'Intel Iris OpenGL Engine';
            if (param === 37445 || param === 7936) return 'Intel Inc.';
            return orig.call(this, param);
        };
    };
    patchWebGL(window.WebGLRenderingContext);
    patchWebGL(window.WebGL2RenderingContext);
})();
