// Diagnostic user script for the phase9a images scene. Keep 96 distinct
// data URLs but cycle four decoded tiles. Check each pixel sample after load.
(() => {
    const original = HTMLCanvasElement.prototype.toDataURL;
    const tiles = [];
    let count = 0;
    HTMLCanvasElement.prototype.toDataURL = function(...args) {
        if (this.width !== 512 || this.height !== 320) return original.apply(this,args);
        const n = count++;
        if (n < 4) {
            const ctx=this.getContext('2d');
            ctx.fillStyle=['#ff0000','#00ff00','#0000ff','#ffffff'][n];
            ctx.fillRect(0,0,this.width,this.height);
            tiles.push(original.apply(this,args));
        }
        return tiles[n%4].replace('image/png;', 'image/png;tile='+n+';');
    };
    addEventListener('load', () => {
        const c=document.createElement('canvas');
        c.width=c.height=1;
        const ctx=c.getContext('2d');
        const images=[...document.images];
        const pixelsOK = images.length===96 && new Set(images.map(i=>i.src)).size===96 &&
            images.every((img,i)=>{
                ctx.drawImage(img,0,0);
                const [r,g,b,a]=ctx.getImageData(0,0,1,1).data;
                return a===255 && [r,g,b].every((v,j)=>v===(i%4===3 || i%4===j ? 255 : 0));
            });
        const sample=window.sample9;
        window.sample9=()=>JSON.stringify({...JSON.parse(sample()),pixelsOK});
    },{once:true});
})();
