// Optional document-start workload for phase9a.html#mixed. Keep the same
// animation and image workload, and exercise the glyph texture cache too.
document.addEventListener('DOMContentLoaded', () => {
    const text = document.createElement('div');
    text.style.cssText = 'position:fixed;left:0;right:0;bottom:0;background:#fff;color:#121212;padding:12px;font:18px/1.5 sans-serif';
    text.textContent = 'Wisp 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz ' +
        '繁體中文排版與字型快取測試。網頁內容、圖片和動畫，捲動時保留原有的文字大小與邊緣平滑效果。';
    document.body.append(text);
}, {once:true});
