defmodule InternetOfDogs.Domain.PhotoTest do
  @moduledoc "Tests for `InternetOfDogs.Domain.Photo`."

  use ExUnit.Case, async: true

  import InternetOfDogs.PhotoFixtures

  alias InternetOfDogs.Domain.Photo

  # Nothing of the metadata survives, in any of the forms it was written in.
  defp refute_metadata(data) do
    for needle <- [secret(), "Exif", "EXIF", "XMP ", "adobe", "Photoshop", "eXIf", "Text"] do
      refute String.contains?(data, needle), "still contains #{needle}"
    end

    # The GPS rationals: 34, 36 and 13 over 1.
    refute String.contains?(data, <<34::32, 1::32, 36::32, 1::32, 13::32, 1::32>>)
  end

  # The marker of every segment of a JPEG, up to its first scan.
  defp jpeg_markers(<<0xFF, 0xD8, rest::binary>>), do: jpeg_markers(rest, [])

  defp jpeg_markers(<<0xFF, 0xDA, _::binary>>, acc), do: Enum.reverse(acc)

  defp jpeg_markers(<<0xFF, marker, size::16, rest::binary>>, acc) do
    <<_::binary-size(^size - 2), rest::binary>> = rest
    jpeg_markers(rest, [marker | acc])
  end

  defp png_types(<<_signature::binary-size(8), chunks::binary>>), do: png_types(chunks, [])
  defp png_types(<<>>, acc), do: Enum.reverse(acc)

  defp png_types(<<size::32, type::binary-size(4), rest::binary>>, acc) do
    <<_::binary-size(^size), _crc::32, rest::binary>> = rest
    png_types(rest, [type | acc])
  end

  describe "sniff/1" do
    test "goes by the first bytes" do
      assert Photo.sniff(jpeg()) == {:ok, "image/jpeg"}
      assert Photo.sniff(png()) == {:ok, "image/png"}
      assert Photo.sniff(webp()) == {:ok, "image/webp"}

      for other <- ["", "GIF89a......", "<svg xmlns=", "<html>", "RIFF1234WAVE", <<0xFF, 0xD8>>] do
        assert Photo.sniff(other) == :error, other
      end
    end
  end

  describe "sanitize/2" do
    test "accepts plain photos of the three types" do
      for {type, data} <- [
            {"image/jpeg", jpeg()},
            {"image/png", png()},
            {"image/webp", webp()}
          ] do
        assert {:ok, photo} = Photo.sanitize(type, data)
        assert photo.content_type == type
        assert photo.byte_size == byte_size(photo.data)
        # What is stored is itself a photo with nothing left to remove.
        assert Photo.sanitize(type, photo.data) == {:ok, photo}
      end
    end

    test "refuses other types, and types the bytes do not have" do
      assert Photo.sanitize("image/svg+xml", "<svg/>") ==
               {:error, "content_type must be one of: image/jpeg, image/png, image/webp"}

      assert Photo.sanitize("image/jpeg", png()) ==
               {:error, "photo is image/png, not image/jpeg"}

      assert Photo.sanitize("image/png", "<html><script>alert(1)</script>") ==
               {:error, "photo is not a JPEG, PNG or WebP image"}
    end

    test "refuses empty photos and photos over 2 MiB, before parsing" do
      assert Photo.max_bytes() == 2_097_152
      assert Photo.sanitize("image/png", "") == {:error, "photo is empty"}

      padded = jpeg() <> :binary.copy(<<0>>, Photo.max_bytes() - byte_size(jpeg()))
      assert {:ok, %{byte_size: size}} = Photo.sanitize("image/jpeg", padded)
      assert size < 1000

      assert Photo.sanitize("image/jpeg", padded <> <<0>>) ==
               {:error, "photo must be at most 2097152 bytes"}
    end
  end

  describe "JPEG" do
    test "loses EXIF with its GPS position, XMP, IPTC, comments and trailing data" do
      tagged = tagged_jpeg()
      assert String.contains?(tagged, secret())
      assert String.contains?(tagged, "Exif")

      {:ok, %{data: data}} = Photo.sanitize("image/jpeg", tagged)
      refute_metadata(data)
      assert Enum.all?(jpeg_markers(data), &(&1 not in 0xE1..0xEF and &1 != 0xFE))
      assert binary_part(data, byte_size(data), -2) == <<0xFF, 0xD9>>
    end

    test "keeps every other byte: tagged and plain photos end up the same" do
      {:ok, %{data: plain}} = Photo.sanitize("image/jpeg", jpeg())
      {:ok, %{data: stripped}} = Photo.sanitize("image/jpeg", tagged_jpeg())
      assert stripped == plain

      # From the first frame on, nothing changes.
      {at, _} = :binary.match(jpeg(), <<0xFF, 0xC0, 0, 17>>)
      image = binary_part(jpeg(), at, byte_size(jpeg()) - at)

      assert plain ==
               <<0xFF, 0xD8>> <>
                 segment(0xE0, <<"JFIF", 0, 1, 1, 0, 72::16, 72::16, 0, 0>>) <> image
    end

    test "loses the thumbnail of its JFIF header, and JFXX segments" do
      <<0xFF, 0xD8, _jfif::binary-size(18), rest::binary>> = jpeg()
      thumbnail = <<"JFIF", 0, 1, 1, 0, 72::16, 72::16, 2, 1, "abcdef">>

      data =
        <<0xFF, 0xD8>> <>
          segment(0xE0, thumbnail) <> segment(0xE0, <<"JFXX", 0, 0x10, "thumb">>) <> rest

      assert Photo.strip("image/jpeg", data) == Photo.strip("image/jpeg", jpeg())
    end

    test "loses metadata between the scans of a progressive photo" do
      {:ok, %{data: data}} = Photo.sanitize("image/jpeg", jpeg())
      {scan_at, _} = :binary.match(data, <<0xFF, 0xDA>>)
      scan = binary_part(data, scan_at, byte_size(data) - scan_at - 2)
      head = binary_part(data, 0, scan_at)

      two_scans = head <> scan <> segment(0xE1, "Exif" <> secret()) <> scan <> <<0xFF, 0xD9>>
      assert Photo.strip("image/jpeg", two_scans) == {:ok, head <> scan <> scan <> <<0xFF, 0xD9>>}
    end

    test "stuffed bytes and restart markers belong to the scan; fill bytes are skipped" do
      frame = segment(0xC0, <<8, 1::16, 1::16, 1, 1, 0x11, 0>>)
      scan = segment(0xDA, <<1, 1, 0, 0, 63, 0>>)
      pixels = <<1, 2, 0xFF, 0x00, 3, 0xFF, 0xD0, 4, 0xFF, 0xD7, 5>>

      assert Photo.strip(
               "image/jpeg",
               <<0xFF, 0xD8, 0xFF, 0xFF>> <> frame <> scan <> pixels <> <<0xFF, 0xFF, 0xD9>>
             ) == {:ok, <<0xFF, 0xD8>> <> frame <> scan <> pixels <> <<0xFF, 0xD9>>}
    end

    test "every truncation is refused" do
      {:ok, %{data: data}} = Photo.sanitize("image/jpeg", jpeg())

      for size <- 0..(byte_size(data) - 1) do
        assert Photo.strip("image/jpeg", binary_part(data, 0, size)) ==
                 {:error, "photo is not a valid JPEG image"},
               "cut at #{size}"
      end
    end

    test "a file without a frame or a scan, or with a bad length, is refused" do
      for data <- [
            <<0xFF, 0xD8, 0xFF, 0xD9>>,
            <<0xFF, 0xD8>> <> segment(0xDA, <<1, 1, 0, 0, 63, 0>>) <> <<1, 0xFF, 0xD9>>,
            <<0xFF, 0xD8, 0xFF, 0xE1, 0, 1, 0xFF, 0xD9>>,
            <<0xFF, 0xD8, 0xFF, 0xC0, 0, 4, 8, 0, 0xFF, 0xD9>>,
            <<0xFF, 0xD8, "not a marker">>
          ] do
        assert Photo.strip("image/jpeg", data) == {:error, "photo is not a valid JPEG image"}
      end
    end
  end

  describe "PNG" do
    test "loses eXIf, tEXt, zTXt, iTXt, tIME, private chunks and trailing data" do
      tagged = tagged_png()
      assert Enum.all?(~w(eXIf tEXt zTXt iTXt tIME prVt), &String.contains?(tagged, &1))

      {:ok, %{data: data}} = Photo.sanitize("image/png", tagged)
      refute_metadata(data)
      assert png_types(data) == ~w(IHDR gAMA IDAT IEND)
    end

    test "a photo without metadata is not changed" do
      assert {:ok, %{data: data}} = Photo.sanitize("image/png", png())
      assert data == png()
    end

    test "every truncation, a bad checksum and an unknown critical chunk are refused" do
      invalid = {:error, "photo is not a valid PNG image"}
      data = png()

      for size <- 0..(byte_size(data) - 1),
          do: assert(Photo.strip("image/png", binary_part(data, 0, size)) == invalid)

      <<head::binary-size(33), rest::binary>> = data
      assert Photo.strip("image/png", head <> png_chunk("ABCD", "x") <> rest) == invalid
      assert Photo.strip("image/png", head <> png_chunk("IEND", "")) == invalid

      <<size::32, "IDAT", first, idat::binary>> = rest
      corrupt = head <> <<size::32, "IDAT", Bitwise.bxor(first, 1), idat::binary>>
      assert Photo.strip("image/png", corrupt) == invalid
    end

    test "a huge canvas in a small file is refused" do
      bomb =
        binary_part(png(), 0, 8) <>
          png_chunk("IHDR", <<60_000::32, 60_000::32, 8, 2, 0, 0, 0>>) <>
          png_chunk("IDAT", "x") <> png_chunk("IEND", "")

      assert Photo.sanitize("image/png", bomb) ==
               {:error, "photo must have at most 50 megapixels"}
    end
  end

  describe "WebP" do
    test "loses EXIF, XMP and unknown chunks, their flags, and trailing data" do
      tagged = tagged_webp()
      assert String.contains?(tagged, "EXIF")
      assert String.contains?(tagged, "XMP ")

      {:ok, %{data: data}} = Photo.sanitize("image/webp", tagged)
      refute_metadata(data)

      # The RIFF size is the new one, and VP8X no longer announces metadata.
      assert data ==
               webp_file(webp_chunk("VP8X", <<0, 0::24, 0::24, 0::24>>) <> webp_image())

      <<"RIFF", size::little-32, _::binary>> = data
      assert size == byte_size(data) - 8
    end

    test "a photo without metadata is not changed" do
      assert {:ok, %{data: data}} = Photo.sanitize("image/webp", webp())
      assert data == webp()
    end

    test "a lossy photo is recognised" do
      frame = <<0::24, 0x9D, 0x01, 0x2A, 16::little-16, 16::little-16, "data!">>
      file = webp_file(webp_chunk("VP8 ", frame))
      assert Photo.strip("image/webp", file) == {:ok, file}

      no_start_code = webp_file(webp_chunk("VP8 ", <<0::24, 1, 2, 3, 16::16, 16::16>>))
      assert {:error, _} = Photo.strip("image/webp", no_start_code)
    end

    test "truncated files, files without an image and animations are refused" do
      invalid = {:error, "photo is not a valid WebP image"}
      data = webp()

      for size <- 0..(byte_size(data) - 1),
          do: assert(Photo.strip("image/webp", binary_part(data, 0, size)) == invalid)

      assert Photo.strip("image/webp", webp_file(webp_chunk("EXIF", exif()))) == invalid

      animated = {:error, "animated photos are not supported"}
      header = webp_chunk("VP8X", <<0x02, 0::24, 0::24, 0::24>>)
      assert Photo.strip("image/webp", webp_file(header <> webp_image())) == animated

      assert Photo.strip("image/webp", webp_file(webp_chunk("ANMF", "x") <> webp_image())) ==
               animated
    end
  end

  test "random bytes never raise" do
    :rand.seed(:exsss, {1, 2, 3})

    for {type, data} <- [
          {"image/jpeg", tagged_jpeg()},
          {"image/png", tagged_png()},
          {"image/webp", tagged_webp()}
        ],
        _ <- 1..500 do
      at = :rand.uniform(byte_size(data)) - 1
      <<before::binary-size(^at), _byte, rest::binary>> = data
      mutated = <<before::binary, :rand.uniform(256) - 1, rest::binary>>
      assert elem(Photo.sanitize(type, mutated), 0) in [:ok, :error]
    end
  end
end
