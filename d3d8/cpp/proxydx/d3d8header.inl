#pragma once
#ifndef _D3D8HEADER_INL_
#define _D3D8HEADER_INL_

#ifdef __cplusplus

D3DXINLINE
RGBVECTOR::RGBVECTOR( DWORD dw )
{
    CONST FLOAT f = 1.0f / 255.0f;
    r = f * (FLOAT) (unsigned char) (dw >> 16);
    g = f * (FLOAT) (unsigned char) (dw >>  8);
    b = f * (FLOAT) (unsigned char) (dw >>  0);
}

D3DXINLINE
RGBVECTOR::RGBVECTOR( CONST RGBVECTOR& c )
{
    r = c.r;
    g = c.g;
    b = c.b;
}

D3DXINLINE
RGBVECTOR::RGBVECTOR( CONST D3DCOLORVALUE& c )
{
    r = c.r;
    g = c.g;
    b = c.b;
}

D3DXINLINE
RGBVECTOR::RGBVECTOR( FLOAT fr, FLOAT fg, FLOAT fb )
{
    r = fr;
    g = fg;
    b = fb;
}


D3DXINLINE
RGBVECTOR::operator DWORD () const
{
    DWORD dwR = r >= 1.0f ? 0xff : r <= 0.0f ? 0x00 : (DWORD) (r * 255.0f + 0.5f);
    DWORD dwG = g >= 1.0f ? 0xff : g <= 0.0f ? 0x00 : (DWORD) (g * 255.0f + 0.5f);
    DWORD dwB = b >= 1.0f ? 0xff : b <= 0.0f ? 0x00 : (DWORD) (b * 255.0f + 0.5f);

    return 0xff000000 | (dwR << 16) | (dwG << 8) | dwB;
}


D3DXINLINE
RGBVECTOR::operator FLOAT * ()
{
    return (FLOAT *) &r;
}

D3DXINLINE
RGBVECTOR::operator CONST FLOAT * () const
{
    return (CONST FLOAT *) &r;
}


D3DXINLINE RGBVECTOR&
RGBVECTOR::operator += ( CONST RGBVECTOR& c )
{
    r += c.r;
    g += c.g;
    b += c.b;
    return *this;
}

D3DXINLINE RGBVECTOR&
RGBVECTOR::operator *= ( FLOAT f )
{
    r *= f;
    g *= f;
    b *= f;
    return *this;
}

D3DXINLINE RGBVECTOR&
RGBVECTOR::operator /= ( FLOAT f )
{
    FLOAT fInv = 1.0f / f;
    r *= fInv;
    g *= fInv;
    b *= fInv;
    return *this;
}


D3DXINLINE RGBVECTOR
RGBVECTOR::operator + ( CONST RGBVECTOR& c ) const
{
    return RGBVECTOR(r + c.r, g + c.g, b + c.b);
}


D3DXINLINE RGBVECTOR
operator * (FLOAT f, CONST RGBVECTOR& c )
{
    return RGBVECTOR(f * c.r, f * c.g, f * c.b);
}


#endif /* __cplusplus */

#endif /* _D3D8HEADER_INL_ */
