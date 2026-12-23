defmodule InternetOfDogs.PhotoFixtures do
  @moduledoc """
  Small real photos, and the metadata a phone would have put in them.

  The JPEG and the PNG are the same 16 x 16 image, written by macOS (the
  JPEG with an EXIF and a Photoshop segment of its own); the WebP is a
  lossless 1 x 1 one.
  """

  import Bitwise

  # Text a leak would show, in the metadata built here.
  @secret "HOME-34.6037,-58.3816"

  @jpeg "/9j/4AAQSkZJRgABAQAASABIAAD/4QBMRXhpZgAATU0AKgAAAAgAAYdpAAQAAAABAAAAGgAAAAAAA6ABAAMA" <>
          "AAABAAEAAKACAAQAAAABAAAAEKADAAQAAAABAAAAEAAAAAD/7QA4UGhvdG9zaG9wIDMuMAA4QklNBAQAAAAA" <>
          "AAA4QklNBCUAAAAAABDUHYzZjwCyBOmACZjs+EJ+/8AAEQgAEAAQAwEiAAIRAQMRAf/EAB8AAAEFAQEBAQEB" <>
          "AAAAAAAAAAABAgMEBQYHCAkKC//EALUQAAIBAwMCBAMFBQQEAAABfQECAwAEEQUSITFBBhNRYQcicRQygZGh" <>
          "CCNCscEVUtHwJDNicoIJChYXGBkaJSYnKCkqNDU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3" <>
          "eHl6g4SFhoeIiYqSk5SVlpeYmZqio6Slpqeoqaqys7S1tre4ubrCw8TFxsfIycrS09TV1tfY2drh4uPk5ebn" <>
          "6Onq8fLz9PX29/j5+v/EAB8BAAMBAQEBAQEBAQEAAAAAAAABAgMEBQYHCAkKC//EALURAAIBAgQEAwQHBQQE" <>
          "AAECdwABAgMRBAUhMQYSQVEHYXETIjKBCBRCkaGxwQkjM1LwFWJy0QoWJDThJfEXGBkaJicoKSo1Njc4OTpD" <>
          "REVGR0hJSlNUVVZXWFlaY2RlZmdoaWpzdHV2d3h5eoKDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2" <>
          "t7i5usLDxMXGx8jJytLT1NXW19jZ2uLj5OXm5+jp6vLz9PX29/j5+v/bAEMADw8PDw8PGg8PGiQaGhokMSQk" <>
          "JCQxPjExMTExPks+Pj4+Pj5LS0tLS0tLS1paWlpaWmlpaWlpdnZ2dnZ2dnZ2dv/bAEMBEhMTHhweNBwcNHtU" <>
          "RVR7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e3t7e//dAAQAAf/aAAwD" <>
          "AQACEQMRAD8A52G09q1IbT2rUhtPatSG09qqrigwGN2P/9k="

  @png "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAABlklEQVR42hXRURVEIQhFUSMYgQhGMAIRiGCE" <>
         "E8EIRiACEYhABCLMG7/ZrMt1jMEcyGAN9kAHNjgDBnfwBj6IQQ5q0IMxJnMikzXZE53Y5EyY3Mmb+CQmOalJ" <>
         "zw8IUxBhCVtQwYQjIFzhCS6EkEIJLR9YzIUs1mIvdGGLs2BxF2/hi1jkoha9PrCZG9mszd7oxjZnw+Zu3sY3" <>
         "sclNbXp/QJmKKEvZiiqmHAXlKk9xJZRUSmn9gDENMZaxDTXMOAbGNZ7hRhhplNH2gcM8yGEd9kEPdjgHDvfw" <>
         "Dn6IQx7q0OcD/wK/Sr4jv9hfkG/1N/x/Fx44BCQU9Pc94zIvclmXfdGLXc79j9/Lu/glLnmpS98PPOZDHuux" <>
         "H/qwx3n/5ffxHv6IRz7q0e8DznTEWc521DHn+D/KdZ7jTjjplNP+gWAGEqxgBxpYcOIf/AYv8CCCDCro+EAy" <>
         "E0lWshNNLDn5P/MmL/Ekkkwq6fxAMQspVrELLaw49S/lFq/wIoosquj6QDMbaVazG22sOf2v8Dav8SaabKrp" <>
         "5geIAnAQC3NfwAAAAABJRU5ErkJggg=="

  @webp "UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA=="

  def secret, do: @secret
  def jpeg, do: Base.decode64!(@jpeg)
  def png, do: Base.decode64!(@png)
  def webp, do: Base.decode64!(@webp)

  @doc "An EXIF block with a GPS position (34 deg 36' 13\" S) and the secret as its description."
  def exif do
    text = @secret <> <<0>>
    text_size = byte_size(text)
    # TIFF header, IFD0 with 2 entries at 8, the text at 38, the GPS IFD after it.
    gps_at = 38 + text_size
    rationals_at = gps_at + 2 + 2 * 12 + 4

    <<"MM", 42::16, 8::32, 2::16>> <>
      <<0x010E::16, 2::16, text_size::32, 38::32>> <>
      <<0x8825::16, 4::16, 1::32, gps_at::32>> <>
      <<0::32>> <>
      text <>
      <<2::16>> <>
      <<0x0001::16, 2::16, 2::32, "S", 0, 0, 0>> <>
      <<0x0002::16, 5::16, 3::32, rationals_at::32>> <>
      <<0::32>> <>
      <<34::32, 1::32, 36::32, 1::32, 13::32, 1::32>>
  end

  @doc "A JPEG segment."
  def segment(marker, body), do: <<0xFF, marker, byte_size(body) + 2::16, body::binary>>

  @doc """
  The JPEG as a phone would write it: EXIF with GPS, XMP, IPTC, a comment,
  and a video appended after the image.
  """
  def tagged_jpeg do
    <<0xFF, 0xD8, rest::binary>> = jpeg()

    <<0xFF, 0xD8>> <>
      segment(0xE1, "Exif" <> <<0, 0>> <> exif()) <>
      segment(0xE1, "http://ns.adobe.com/xap/1.0/" <> <<0>> <> "<x>#{@secret}</x>") <>
      segment(0xED, "Photoshop 3.0" <> <<0>> <> @secret) <>
      segment(0xFE, @secret) <>
      rest <> "ftypmp42" <> @secret
  end

  @doc "A PNG chunk."
  def png_chunk(type, body),
    do: <<byte_size(body)::32, type::binary, body::binary, :erlang.crc32([type, body])::32>>

  @doc "The PNG with every kind of metadata chunk, before and after its pixels."
  def tagged_png do
    <<head::binary-size(33), rest::binary>> = png()
    body = binary_part(rest, 0, byte_size(rest) - 12)

    head <>
      png_chunk("eXIf", exif()) <>
      png_chunk("gAMA", <<45_455::32>>) <>
      png_chunk("tEXt", "Comment" <> <<0>> <> @secret) <>
      png_chunk("zTXt", "Comment" <> <<0, 0>> <> :zlib.compress(@secret)) <>
      png_chunk("iTXt", "XML:com.adobe.xmp" <> <<0, 0, 0, 0, 0>> <> @secret) <>
      body <>
      png_chunk("tIME", <<2026::16, 12, 23, 10, 0, 0>>) <>
      png_chunk("prVt", @secret) <>
      png_chunk("IEND", "") <> @secret
  end

  @doc "A WebP chunk, padded to an even size."
  def webp_chunk(type, body) do
    <<type::binary, byte_size(body)::little-32, body::binary,
      0::size(8 * band(byte_size(body), 1))>>
  end

  @doc "A WebP file of these chunks."
  def webp_file(chunks), do: <<"RIFF", byte_size(chunks) + 4::little-32, "WEBP", chunks::binary>>

  @doc "The only chunk of the plain WebP."
  def webp_image do
    <<"RIFF", _size::32, "WEBP", image::binary>> = webp()
    image
  end

  @doc "The WebP in the extended format, with EXIF, XMP and an unknown chunk."
  def tagged_webp do
    webp_file(
      webp_chunk("VP8X", <<0x0C, 0::24, 0::little-24, 0::little-24>>) <>
        webp_image() <>
        webp_chunk("EXIF", exif()) <>
        webp_chunk("XMP ", "<x>#{@secret}</x>") <>
        webp_chunk("Priv", @secret)
    ) <> @secret
  end
end
