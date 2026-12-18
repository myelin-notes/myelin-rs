export function create(page, resize) {
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;display:none;overflow:hidden;background:white";
    const frame = document.createElement("iframe");
    frame.title = "Code output";
    frame.sandbox = "allow-scripts";
    frame.referrerPolicy = "no-referrer";
    frame.style.cssText = "display:block;border:0;transform-origin:0 0";
    const receive = event => {
        if (event.source === frame.contentWindow && Number.isFinite(event.data)) resize(event.data);
    };
    window.addEventListener("message", receive);
    frame.srcdoc = page;
    host.append(frame);
    document.body.append(host);
    return {host, frame, receive};
}

export function place({host, frame}, [x,y,w,h], zoom, clip, mask) {
    let path = "";
    for (let i = 0; i < mask.length; i += 4) {
        const [l,t,width,height] = mask.subarray(i,i+4);
        path += `M${l} ${t}h${width}v${height}h-${width}Z`;
    }
    Object.assign(host.style, {
        display: "block", left: x+"px", top: y+"px", width: w+"px", height: h+"px",
        clipPath: path ? `path("${path}")` : "none"
    });
    Object.assign(frame.style, {
        width: w/zoom+"px", height: (h/zoom+clip)+"px",
        transform: `scale(${zoom}) translateY(-${clip}px)`
    });
}

export function hide({host}) {
    host.style.display = "none";
}

export function destroy({host, receive}) {
    window.removeEventListener("message", receive);
    host.remove();
}
