# Wisp SVG viewport patch

This directory contains the production sources and resources of
[servo-net de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/net)
under [MPL 2.0](LICENSE). The manifest expands workspace dependencies,
pins sibling Servo crates to the same commit and adds svgtypes 0.16.2.
Upstream tests and dev dependencies remain in the upstream repository.

In image_cache.rs, parse the XML once using usvg 0.50's options and pass
the document to Tree::from_xmltree. Retain only viewBox dimensions and
aspect ratio settings alongside the cached tree. At raster time compose
the destination viewBox mapping with the inverse intrinsic mapping.
The existing clipping, allocation limits and cache keys still apply.
The XML lives through tree conversion and may increase peak decode memory.
SVGs without a valid viewBox or with an explicit root transform attribute
keep Servo's original mapping. CSS root transforms need separate testing.

The connector and DevTools-related changes are scoped lint expectations
for upstream code compiled as a local package. They retain the original
TLS provider selection and request processing.

On upgrade compare the upstream rasterizer and usvg parser options again.
Remove this override once upstream passes tests/phase45a.html including
alignment, intentional stretching, intrinsic padding and external images.

Phase 9F adds a per-pipeline static raster reuse index in raster_reuse.rs.
Only fully received, CORS-safe, byte-identical sources with matching requesting
origin and CORS setting can share immutable RGBA pixel storage. No lookup
before network completion, no shared WebRender key, no SVG or animated records.
The FIFO holds at most 32 encoded buffers and 256 KiB of buffer capacity.
Decoded bytes are weak references. Normal cache clearing drops the index.
Content-Length reservations start at most at 256 KiB and grow with real data.
The diagnostic-only counters separate avoided decodes from concurrent decodes
that only merge on completion. See docs/phase-9f.md for the measurements.

http_cache.rs limits complete response bodies in memory to 64 MiB. Upstream only
limits the number of entries. After each 4 MiB of new data, the entries validated
longest ago are removed until the rest use at most 48 MiB. Entries that are
locked or still receiving data are never removed.

wisp_downloads.rs turns navigation responses that cannot be shown into downloads.
fetch/methods.rs and http_loader.rs call it for navigations of documents and
frames only. A response is taken over when it is an attachment, has a MIME type
Servo cannot display, was marked by Wisp's page script for a same-origin
a[download] link, or was requested by the user. The request is the page's own,
so cookies, referrer, redirects and origin checks stay in Servo. HTTP bodies go
to the embedder before they are buffered. The page receives 204 No Content and
stays in place. Without a registered sink the behavior is upstream's.
On upgrade compare the two call sites. Remove this once Servo reports downloads
to the embedder.

connector.rs binds an accepted certificate error to its host. Upstream accepts
the certificate for every host, so a server whose warning was dismissed once
could use the same certificate to impersonate other sites. The warning
page sends its host together with the secret. has_exception() lets the address bar show the state.
http_loader.rs reports the innermost error as the reason, removes characters
with a meaning in HTML from it, and withholds the certificate for HSTS hosts so
that the warning page cannot offer an exception (RFC 6797 section 12.1).

decoder.rs reads a compressed response to the end of the message. Upstream dropped
the body at the end of the compressed data, before the final empty HTTP/2 frame or
the last chunk of HTTP/1. Almost every compressed response then sent RST_STREAM.
Servers treat hundreds of cancelled streams as an attack and close the connection,
which failed every other request on it. HTTP/1 connections could not be used again.
At most 64 KiB and five seconds are spent on the rest.

http_loader.rs sends a GET, HEAD or OPTIONS request without a body again, at most
twice, when its connection is lost before an answer. Other requests are never sent
twice. When the connection is lost inside a response of known length, the cache drops
the partial file, and a script or style sheet fails instead of running half of it.

connector.rs tries the next address after 250 ms (RFC 8305). Upstream waits for the
first one to fail, which takes seconds for localhost servers that only use IPv4.

wisp_downloads.rs can also replace a navigation response with a page of the embedder,
which Wisp uses to show PDF documents. The replacement keeps X-Frame-Options and the
frame-ancestors policy of the original response.
phase14_network and phase14_pdf cover these changes.

## Six requests per host

host_limit.rs lets a host without HTTP/2 answer six requests at a time, at most five of them for
pictures. Upstream opened a connection for every file of a page, 60 for a page with 60 pictures.
The firewall of www.post.gov.tw then blocked the address of the user for some seconds and the page
stayed blank. Pages, media and event streams do not wait. A canceled load leaves the queue.

A download also carries what is needed to continue it: address, request headers and a validator
(`Resume`). It is only there if the server accepts ranges and the body is not encoded.

## Accepted certificates

The warning page of a bad certificate gets the certificate followed by a secret for this one warning,
and sends both back when the user goes on. Upstream compared one secret of the whole process, which a
page in another process does not know. The host now comes from the warning instead of the page.

## SVG files without a size

image_cache.rs sets `ImageMetadata::only_ratio` for a root element with a `viewBox` whose `width` and `height` are
missing, `auto` or percentages.

service_workers.rs: the registrations of service workers, on disk and for each page, and the requests that a worker answers.
A worker that does not answer for a minute is passed over. Without registrations a request costs one look at an empty list.
