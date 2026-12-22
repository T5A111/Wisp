# Wisp error pages

Resources from [Servo de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/default-resources)
under [MPL 2.0](LICENSE).

badcert.html, neterror.html and crash.html are Wisp's own pages. They keep the
upstream placeholders. servo-net removes HTML characters from the certificate
error text, because a server chooses part of it and badcert.html contains the
secret that allows an exception. When the bytes are empty (HSTS sites) the page
offers no exception.

On upgrade compare lib.rs and the placeholders in servoparser/mod.rs.
