defmodule InternetOfDogs.Domain.Photo do
  @moduledoc """
  Photos attached to community reports: format checks and metadata removal,
  in pure Elixir (no image library, no NIF).

  Anyone can upload a photo and anyone can download it, and phones write the
  GPS position of the photo (often the reporter's home) into the file. So a
  photo is never stored as it arrived: `sanitize/2` walks the container
  format and rebuilds the file from the parts a decoder needs, leaving out
  the rest. The pixels are not decoded or changed.

  | Format | Kept | Dropped |
  | --- | --- | --- |
  | JPEG | a bare JFIF header (`APP0`, without its thumbnail), tables, frames and scans | `APP1`..`APP15` (EXIF, XMP, ICC, IPTC), other `APP0`, comments |
  | PNG | `IHDR`, `PLTE`, `IDAT`, `IEND`, `tRNS`, `gAMA`, `cHRM`, `sRGB` | every other chunk (`eXIf`, `tEXt`, `zTXt`, `iTXt`, `tIME`, private ones) |
  | WebP | `VP8X`, `VP8 `, `VP8L`, `ALPH`, `ICCP` | every other chunk (`EXIF`, `XMP `, unknown ones) |

  Bytes after the end of the image are dropped too: phones append whole
  videos there ("motion photos"), with their own GPS tags. A file that does
  not parse to its end is refused, never stored in part.

  Dropping EXIF also drops the orientation tag, so clients should turn the
  pixels upright before uploading (the web app redraws every photo).
  """

  import Bitwise

  @max_bytes 2 * 1024 * 1024
  @max_photos 3
  # A small file can declare a huge canvas that exhausts a viewer's memory.
  @max_pixels 50_000_000

  @png_signature <<0x89, "PNG", 0x0D, 0x0A, 0x1A, 0x0A>>
  @png_kept ["IHDR", "PLTE", "IDAT", "IEND", "tRNS", "gAMA", "cHRM", "sRGB"]
  @webp_kept ["VP8X", "VP8 ", "VP8L", "ALPH", "ICCP"]

  # `VP8X` flags: metadata that is dropped (EXIF, XMP), and animation.
  @vp8x_metadata_flags 0x0C
  @vp8x_animation_flag 0x02

  @type content_type :: String.t()

  @typedoc "A photo safe to store and serve, with the type its bytes really have."
  @type t :: %{content_type: content_type(), byte_size: pos_integer(), data: binary()}

  @doc "The largest photo accepted, in decoded bytes: 2 MiB."
  @spec max_bytes() :: pos_integer()
  def max_bytes, do: @max_bytes

  @doc "The most photos a report can have."
  @spec max_photos() :: pos_integer()
  def max_photos, do: @max_photos

  @doc "The content types a photo can have."
  @spec content_types() :: [content_type()]
  def content_types, do: ["image/jpeg", "image/png", "image/webp"]

  @doc "The content type of a file by its first bytes, or `:error`."
  @spec sniff(binary()) :: {:ok, content_type()} | :error
  def sniff(<<0xFF, 0xD8, 0xFF, _::binary>>), do: {:ok, "image/jpeg"}
  def sniff(<<@png_signature, _::binary>>), do: {:ok, "image/png"}
  def sniff(<<"RIFF", _size::binary-size(4), "WEBP", _::binary>>), do: {:ok, "image/webp"}
  def sniff(_data), do: :error

  @doc """
  Check a photo uploaded as `declared` and remove its metadata. The declared
  type must be the one the bytes have, so what is served later is what it
  says it is. The error is a message for API clients.
  """
  @spec sanitize(String.t(), binary()) :: {:ok, t()} | {:error, String.t()}
  def sanitize(declared, data) do
    with :ok <- check_declared(declared),
         :ok <- check_size(data),
         :ok <- check_type(declared, data),
         {:ok, stripped} <- strip(declared, data) do
      {:ok, %{content_type: declared, byte_size: byte_size(stripped), data: stripped}}
    end
  end

  defp check_declared(declared) do
    if declared in content_types(),
      do: :ok,
      else: {:error, "content_type must be one of: " <> Enum.join(content_types(), ", ")}
  end

  defp check_size(<<>>), do: {:error, "photo is empty"}
  defp check_size(data) when byte_size(data) <= @max_bytes, do: :ok
  defp check_size(_data), do: {:error, "photo must be at most #{@max_bytes} bytes"}

  defp check_type(declared, data) do
    case sniff(data) do
      {:ok, ^declared} -> :ok
      {:ok, actual} -> {:error, "photo is #{actual}, not #{declared}"}
      :error -> {:error, "photo is not a JPEG, PNG or WebP image"}
    end
  end

  @doc "Rebuild a file of a known type without its metadata (see the module doc)."
  @spec strip(content_type(), binary()) :: {:ok, binary()} | {:error, String.t()}
  def strip("image/jpeg", data), do: strip_jpeg(data)
  def strip("image/png", data), do: strip_png(data)
  def strip("image/webp", data), do: strip_webp(data)

  defp malformed(format), do: {:error, "photo is not a valid #{format} image"}

  defp check_pixels(width, height, _format)
       when width > 0 and height > 0 and width * height <= @max_pixels,
       do: :ok

  defp check_pixels(width, height, _format) when width * height > @max_pixels,
    do: {:error, "photo must have at most #{div(@max_pixels, 1_000_000)} megapixels"}

  defp check_pixels(_width, _height, format), do: malformed(format)

  # JPEG -------------------------------------------------------------------

  defp strip_jpeg(<<0xFF, 0xD8, rest::binary>>),
    do: jpeg_segments(rest, [<<0xFF, 0xD8>>], %{frame: false, scan: false})

  defp strip_jpeg(_data), do: malformed("JPEG")

  # Any number of 0xFF fill bytes may precede a marker.
  defp jpeg_segments(<<0xFF, 0xFF, rest::binary>>, acc, seen),
    do: jpeg_segments(<<0xFF, rest::binary>>, acc, seen)

  # End of image: whatever follows is not part of it.
  defp jpeg_segments(<<0xFF, 0xD9, _trailing::binary>>, acc, %{frame: true, scan: true}),
    do: {:ok, finish([<<0xFF, 0xD9>> | acc])}

  defp jpeg_segments(<<0xFF, marker, size::16, rest::binary>>, acc, seen)
       when marker in 0xC0..0xCF or marker in 0xDA..0xFE do
    body_size = size - 2

    case rest do
      <<body::binary-size(^body_size), rest::binary>> when body_size >= 0 ->
        jpeg_segment(marker, body, rest, acc, seen)

      _ ->
        malformed("JPEG")
    end
  end

  defp jpeg_segments(_data, _acc, _seen), do: malformed("JPEG")

  # The JFIF header, without the thumbnail it can embed.
  defp jpeg_segment(
         0xE0,
         <<"JFIF", 0, header::binary-size(7), _thumbnail::binary>>,
         rest,
         acc,
         s
       ),
       do: jpeg_segments(rest, [<<0xFF, 0xE0, 16::16, "JFIF", 0, header::binary, 0, 0>> | acc], s)

  # Every other application segment, and comments.
  defp jpeg_segment(marker, _body, rest, acc, seen) when marker in 0xE0..0xEF or marker == 0xFE,
    do: jpeg_segments(rest, acc, seen)

  # Start of scan: its entropy-coded data runs up to the next marker.
  defp jpeg_segment(0xDA, body, rest, acc, %{frame: true} = seen) do
    scan_size = jpeg_scan_size(rest, 0)
    <<scan::binary-size(^scan_size), rest::binary>> = rest
    acc = [scan, jpeg_bytes(0xDA, body) | acc]
    jpeg_segments(rest, acc, %{seen | scan: true})
  end

  # Start of frame (0xC4, 0xC8 and 0xCC are tables and a reserved marker).
  defp jpeg_segment(marker, body, rest, acc, seen)
       when marker in 0xC0..0xCF and marker not in [0xC4, 0xC8, 0xCC] do
    with <<_precision, height::16, width::16, _::binary>> <- body,
         :ok <- check_pixels(width, height, "JPEG") do
      jpeg_segments(rest, [jpeg_bytes(marker, body) | acc], %{seen | frame: true})
    else
      {:error, _} = error -> error
      _ -> malformed("JPEG")
    end
  end

  # Quantisation, Huffman and arithmetic tables, restart interval, number of
  # lines, hierarchical progression, expand reference.
  defp jpeg_segment(marker, body, rest, acc, seen)
       when marker in [0xC4, 0xCC] or marker in 0xDB..0xDF,
       do: jpeg_segments(rest, [jpeg_bytes(marker, body) | acc], seen)

  defp jpeg_segment(_marker, _body, _rest, _acc, _seen), do: malformed("JPEG")

  defp jpeg_bytes(marker, body), do: <<0xFF, marker, byte_size(body) + 2::16, body::binary>>

  # In scan data 0xFF is followed by 0x00 (a stuffed byte) or a restart
  # marker; any other marker ends the scan.
  defp jpeg_scan_size(<<0xFF, next, rest::binary>>, size) when next == 0 or next in 0xD0..0xD7,
    do: jpeg_scan_size(rest, size + 2)

  defp jpeg_scan_size(<<0xFF, _::binary>>, size), do: size
  defp jpeg_scan_size(<<_, rest::binary>>, size), do: jpeg_scan_size(rest, size + 1)
  defp jpeg_scan_size(<<>>, size), do: size

  # PNG --------------------------------------------------------------------

  defp strip_png(
         <<@png_signature, 13::32, "IHDR", width::32, height::32, _::binary-size(5), _crc::32,
           _::binary>> = data
       ) do
    with :ok <- check_pixels(width, height, "PNG") do
      <<@png_signature, chunks::binary>> = data
      png_chunks(chunks, [@png_signature], false)
    end
  end

  defp strip_png(_data), do: malformed("PNG")

  defp png_chunks(<<size::32, type::binary-size(4), rest::binary>>, acc, image_data?) do
    case rest do
      <<body::binary-size(^size), crc::32, rest::binary>> ->
        chunk = <<size::32, type::binary, body::binary, crc::32>>

        cond do
          :erlang.crc32([type, body]) != crc -> malformed("PNG")
          type == "IEND" and image_data? -> {:ok, finish([chunk | acc])}
          type == "IEND" -> malformed("PNG")
          type in @png_kept -> png_chunks(rest, [chunk | acc], image_data? or type == "IDAT")
          png_critical?(type) -> malformed("PNG")
          true -> png_chunks(rest, acc, image_data?)
        end

      _ ->
        malformed("PNG")
    end
  end

  defp png_chunks(_data, _acc, _image_data?), do: malformed("PNG")

  # A decoder must understand every chunk whose type starts with a capital.
  defp png_critical?(<<first, _::binary>>), do: first in ?A..?Z

  # WebP -------------------------------------------------------------------

  defp strip_webp(<<"RIFF", size::little-32, "WEBP", rest::binary>>) do
    chunks_size = size - 4

    case rest do
      <<chunks::binary-size(^chunks_size), _trailing::binary>> when chunks_size > 0 ->
        with {:ok, kept} <- webp_chunks(chunks, [], false) do
          {:ok, <<"RIFF", byte_size(kept) + 4::little-32, "WEBP", kept::binary>>}
        end

      _ ->
        malformed("WebP")
    end
  end

  defp strip_webp(_data), do: malformed("WebP")

  defp webp_chunks(<<>>, acc, true), do: {:ok, finish(acc)}

  defp webp_chunks(<<type::binary-size(4), size::little-32, rest::binary>>, acc, image?) do
    # Chunks are padded to an even size.
    padding = band(size, 1)

    case rest do
      <<body::binary-size(^size), _::binary-size(^padding), rest::binary>> ->
        with {:ok, body} <- webp_chunk(type, body) do
          acc = if type in @webp_kept, do: [webp_bytes(type, body) | acc], else: acc
          webp_chunks(rest, acc, image? or type in ["VP8 ", "VP8L"])
        end

      _ ->
        malformed("WebP")
    end
  end

  defp webp_chunks(_data, _acc, _image?), do: malformed("WebP")

  # The extended header announces the chunks that follow, so the flags of
  # the dropped ones are cleared.
  defp webp_chunk("VP8X", <<flags, reserved::24, width::little-24, height::little-24>>) do
    if band(flags, @vp8x_animation_flag) == 0 do
      with :ok <- check_pixels(width + 1, height + 1, "WebP") do
        flags = band(flags, bxor(0xFF, @vp8x_metadata_flags))
        {:ok, <<flags, reserved::24, width::little-24, height::little-24>>}
      end
    else
      {:error, "animated photos are not supported"}
    end
  end

  defp webp_chunk(
         "VP8 ",
         <<_tag::24, 0x9D, 0x01, 0x2A, width::little-16, height::little-16, _::binary>> = body
       ) do
    # The top two bits of each are an upscaling hint.
    with :ok <- check_pixels(band(width, 0x3FFF), band(height, 0x3FFF), "WebP"), do: {:ok, body}
  end

  defp webp_chunk("VP8L", <<0x2F, bits::little-32, _::binary>> = body) do
    width = band(bits, 0x3FFF) + 1
    height = band(bsr(bits, 14), 0x3FFF) + 1
    with :ok <- check_pixels(width, height, "WebP"), do: {:ok, body}
  end

  defp webp_chunk(type, _body) when type in ["VP8X", "VP8 ", "VP8L"], do: malformed("WebP")

  defp webp_chunk(type, _body) when type in ["ANIM", "ANMF"],
    do: {:error, "animated photos are not supported"}

  defp webp_chunk(_type, body), do: {:ok, body}

  defp webp_bytes(type, body) do
    padding = if band(byte_size(body), 1) == 1, do: <<0>>, else: <<>>
    <<type::binary, byte_size(body)::little-32, body::binary, padding::binary>>
  end

  defp finish(parts), do: parts |> Enum.reverse() |> IO.iodata_to_binary()
end
